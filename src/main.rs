//! Menu bar app: tray icon + popover window (tao + wry) on the main thread; network work on a
//! tokio runtime that reports back through `EventLoopProxy` user events.
//!
//! Window choice: a plain tao `NSWindow` (borderless, transparent, floating) in an app with the
//! `Accessory` activation policy, not an `NSPanel`. tao's window can become key (its
//! `canBecomeKeyWindow` follows `focusable`, true by default), and `Window::set_focus` activates
//! the app (`activateIgnoringOtherApps`), so `WindowEvent::Focused(false)` fires when the user
//! clicks anywhere else. An `NSPanel` would avoid activating the app, but tao cannot create
//! one without swizzling its window class, and blur-to-hide is what the popover needs.
//!
//! Service lifecycle: the `Service` (which reads the Keychain and may block on an access
//! prompt) is always built on a blocking tokio thread and handed to the loop as
//! `UserEvent::ServiceReady`, at startup and after the setup screen saves. The swap is a plain
//! `Arc` replacement: work already running on the old service finishes on it, and snapshots
//! taken from an older service are dropped (generation check).
//!
//! First run: when `prefs.json` says the welcome was never finished, the popover opens by itself
//! (no Dock icon) and the UI shows the welcome screens (`onboarding_get`).
//!
//! Subcommand: `ac-bar diagnose` prints a network report (VPN troubleshooting) and exits; no GUI.
//! Flags: `--demo` (fake in-memory ACs; never touches the Keychain or config.toml). Env: `AC_BAR_EXIT_AFTER_MS=<n>` exits after n ms,
//! `AC_BAR_SHOW_ON_START=1` opens the popover at launch, `AC_BAR_DEBUG=1` logs IPC/focus
//! events (message kinds and sizes only, never payloads).
use ac_bar::config::Config;
use ac_bar::drivers::midea::MideaDriver;
use ac_bar::i18n::{self, Locale};
use ac_bar::ipc::{self, js_call, IpcMsg};
use ac_bar::login_item::{self, FakeLoginItem, LoginItem, LoginItemStatus, SystemLoginItem};
use ac_bar::midea_cloud::{self, CloudFlow, FetchError, FetchRequest, Keys};
use ac_bar::model::{Command, ErrorCode, ErrorInfo};
use ac_bar::popover::{self, CachedPush, PageState, Rect, Size, WIDTH};
use ac_bar::prefs::Prefs;
use ac_bar::secrets;
use ac_bar::service::{guarded, AcView, Service};
use ac_bar::setup::{self, SecretState, SecretStatus};
use serde_json::{json, Value};
use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tao::dpi::{LogicalPosition, LogicalSize};
use tao::event::{Event, StartCause, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy, EventLoopWindowTarget};
use tao::platform::macos::{ActivationPolicy, EventLoopExtMacOS, EventLoopWindowTargetExtMacOS};
use tao::window::{Window, WindowBuilder};
use tray_icon::menu::{Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem, Submenu};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use window_vibrancy::{apply_vibrancy, NSVisualEffectMaterial, NSVisualEffectState};
use wry::http::{header, Response, StatusCode};
use wry::{PageLoadEvent, WebView, WebViewBuilder, WebViewBuilderExtDarwin};

const SCHEME: &str = "acbar";
const ORIGIN: &str = "acbar://localhost/";
/// No remote content of any kind; scripts and styles only from the embedded set.
const CSP: &str = "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self' data:; \
                   connect-src 'none'; base-uri 'none'; form-action 'none'";
const INITIAL_HEIGHT: f64 = 240.0;
const CORNER_RADIUS: f64 = 14.0;
/// A tray click this soon after a blur-hide is the click that caused the blur: keep it closed.
const REOPEN_GUARD: Duration = Duration::from_millis(300);

const ICON_1X: &[u8] = include_bytes!("../assets/tray-icon.png");
const ICON_2X: &[u8] = include_bytes!("../assets/tray-icon@2x.png");

/// The embedded UI. `mock.js` (browser preview only) is deliberately absent: it gets a 404.
fn asset(path: &str) -> Option<(&'static str, &'static str)> {
    const JS: &str = "text/javascript; charset=utf-8";
    Some(match path {
        "/" | "/index.html" => (include_str!("../ui/index.html"), "text/html; charset=utf-8"),
        "/app.css" => (include_str!("../ui/app.css"), "text/css; charset=utf-8"),
        "/app.js" => (include_str!("../ui/app.js"), JS),
        "/logic.js" => (include_str!("../ui/logic.js"), JS),
        "/i18n.js" => (include_str!("../ui/i18n.js"), JS),
        "/setup.js" => (include_str!("../ui/setup.js"), JS),
        "/onboarding.js" => (include_str!("../ui/onboarding.js"), JS),
        _ => return None,
    })
}

fn serve(path: &str) -> Response<Cow<'static, [u8]>> {
    let res = match asset(path) {
        Some((body, ctype)) => Response::builder()
            .header(header::CONTENT_TYPE, ctype)
            .header(header::CONTENT_SECURITY_POLICY, CSP)
            .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
            .header(header::CACHE_CONTROL, "no-store")
            .body(Cow::Borrowed(body.as_bytes())),
        None => Response::builder()
            .status(StatusCode::NOT_FOUND)
            .body(Cow::Borrowed(&[][..])),
    };
    res.unwrap_or_else(|_| Response::new(Cow::Borrowed(&[][..])))
}

enum UserEvent {
    Tray(TrayIconEvent),
    Menu(MenuEvent),
    Ipc(String),
    /// Snapshot taken from the service of that generation.
    Snapshot(u64, Vec<AcView>),
    CommandFailed(String, ErrorInfo),
    /// A command on the service of that generation succeeded.
    CommandOk(u64),
    /// A service built off the main thread (generation, service, Keychain pass result).
    ServiceReady(u64, Arc<Service>, SecretStatus, Option<ErrorInfo>),
    /// Setup saved: rebuild the service.
    Rebuild,
    /// `window.acbar.<func>(args)` computed off the main thread.
    Call(&'static str, Vec<Value>),
    /// The web view started / finished loading a page (first load or a reload).
    PageStarted,
    PageFinished,
    /// The web content process died (the page is gone): reload it.
    WebContentTerminated,
    DebugShow,
    /// A discovery scan (`onDiscovered`) or hub listing (`onHubs`) finished: clear its in-flight
    /// flag, then reply.
    ScanDone(Scan, Value),
    /// "Get token and key" finished (request id; the unit's id and its keys, or the error).
    CloudDone(u32, Result<(u64, Keys), FetchError>),
    /// The pending keys of that generation reached `midea_cloud::PENDING_TTL`.
    CloudExpire(u64),
    Exit,
}

#[derive(Clone, Copy)]
enum Scan {
    Midea,
    Hubs,
}

fn debug() -> bool {
    std::env::var_os("AC_BAR_DEBUG").is_some()
}

fn log(line: &str) {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    let ms = START.get_or_init(Instant::now).elapsed().as_millis();
    eprintln!("ac-bar: +{ms}ms {line}");
}

fn empty_service() -> Service {
    Service::with_backends(Config::default(), HashMap::new())
}

fn err_info(code: ErrorCode, detail: &str) -> ErrorInfo {
    ErrorInfo {
        code,
        detail: Some(detail.into()),
    }
}

/// `{ "ok": v }` / `{ "err": ErrorInfo }`, the shape every async setup reply uses.
fn result_json<T: serde::Serialize>(r: Result<T, ErrorInfo>) -> Value {
    match r {
        Ok(v) => json!({ "ok": v }),
        Err(e) => json!({ "err": e }),
    }
}

/// Config file for setup: missing = empty (first run); unreadable/invalid = empty plus the
/// error code so the setup screen can say saving will replace it (RF 4: never a panic).
fn load_config_for_setup() -> (Config, Option<String>) {
    match Config::default_path().and_then(|p| Config::load(&p)) {
        Ok(cfg) => (cfg, None),
        Err(e) if e.is_not_found() => (Config::default(), None),
        Err(e) => (Config::default(), Some(e.to_string())),
    }
}

/// Normal mode, blocking (Keychain). A missing or invalid config yields an empty service
/// (the UI shows its empty state with a way into setup); problems are logged as codes only.
fn build_real_service() -> (Service, SecretStatus, Option<ErrorInfo>) {
    let cfg = match Config::default_path().and_then(|p| Config::load(&p)) {
        Ok(cfg) => cfg,
        Err(e) => {
            log(&format!("config_error code={e}"));
            Config::default()
        }
    };
    // One Keychain pass (stops at the first denial) shared by the drivers and the setup screen.
    let keys = secrets::Snapshot::read();
    let status = setup::status_of(&keys);
    let svc = Service::from_config_with(&cfg, &keys).unwrap_or_else(|e| {
        log(&format!("service_error code={e}"));
        empty_service()
    });
    (svc, status, keys.error())
}

/// macOS "Reduce transparency" (WKWebView may not expose `prefers-reduced-transparency`).
fn reduce_transparency() -> bool {
    objc2_app_kit::NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceTransparency()
}

fn decode_icon(bytes: &[u8], scale: f64) -> Option<Icon> {
    let mut reader = png::Decoder::new(std::io::Cursor::new(bytes))
        .read_info()
        .ok()?;
    let mut buf = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut buf).ok()?;
    if info.color_type != png::ColorType::Rgba || info.bit_depth != png::BitDepth::Eight {
        return None;
    }
    buf.truncate(info.buffer_size());
    Icon::from_rgba_with_scale(buf, info.width, info.height, scale).ok()
}

struct App {
    locale: Locale,
    demo: bool,
    /// None until the first `ServiceReady`; `get_state` waits for it.
    service: Option<Arc<Service>>,
    /// Generation of `service`, and of the latest build requested.
    service_gen: u64,
    build_gen: u64,
    /// From the service build's Keychain pass; the setup screen reuses it (no second prompt).
    /// All `Unknown` until the first build finishes.
    secret_status: SecretStatus,
    keychain_error: Option<ErrorInfo>,
    /// Vibrancy failed: the UI must use its solid surface.
    vibrancy_failed: bool,
    /// What the loaded page has been told (reset when a new page loads).
    page: PageState,
    _app_menu: Option<Menu>,
    rt: tokio::runtime::Handle,
    /// Owned here so Quit can shut it down without waiting for blocking tasks (a Keychain
    /// prompt, a setup save): dropping a `Runtime` waits for them.
    runtime: Option<tokio::runtime::Runtime>,
    proxy: EventLoopProxy<UserEvent>,
    window: Window,
    webview: WebView,
    tray: Option<TrayIcon>,
    quit_id: Option<MenuId>,
    /// Last content height reported by the UI (unclamped).
    content_height: f64,
    /// Top-left of the shown popover and the height of its screen.
    anchor: (f64, f64),
    screen_height: f64,
    hidden_at: Option<Instant>,
    snap_in_flight: bool,
    snap_queued: bool,
    /// When to push cached views after commands (all commands done, no snapshot in flight).
    cached_push: CachedPush,
    debug: bool,
    /// The real `SMAppService` login item, or an in-memory fake in demo mode.
    login_item: Arc<dyn LoginItem>,
    /// Demo mode keeps "welcome finished" in memory (never writes prefs.json).
    demo_onboarding_done: bool,
    /// A Midea discovery scan / Tuya hub listing is running: a second request is ignored.
    discovering: bool,
    listing_hubs: bool,
    /// "Get token and key": the fetch in flight and the keys waiting for Save (memory only).
    cloud: CloudFlow,
}

impl App {
    /// Runs a `window.acbar.*` call. Only ever given output of `ipc::js_call`, which emits
    /// every argument as a serde_json literal: no untrusted text is spliced into code.
    fn run_js(&self, js: &str) {
        if let Err(e) = self.webview.evaluate_script(js) {
            log(&format!("eval_error {e}"));
        }
    }

    /// Hidden Edit menu: an Accessory app has no menu bar, but its key equivalents still
    /// route Cmd+C/V/X/A/Z to the focused text field (paste into the setup screen).
    fn build_app_menu(&mut self) {
        let edit = Submenu::with_items(
            i18n::t(&self.locale, "menu.edit", &[]),
            true,
            &[
                &PredefinedMenuItem::undo(None),
                &PredefinedMenuItem::redo(None),
                &PredefinedMenuItem::separator(),
                &PredefinedMenuItem::cut(None),
                &PredefinedMenuItem::copy(None),
                &PredefinedMenuItem::paste(None),
                &PredefinedMenuItem::select_all(None),
            ],
        );
        match edit.and_then(|e| Menu::with_items(&[&e])) {
            Ok(menu) => {
                menu.init_for_nsapp();
                self._app_menu = Some(menu);
            }
            Err(e) => log(&format!("menu_error {e}")),
        }
    }

    /// Builds the service off the main thread; the result arrives as `ServiceReady`.
    fn spawn_build(&mut self) {
        self.build_gen += 1;
        let (gen, proxy, demo) = (self.build_gen, self.proxy.clone(), self.demo);
        self.rt.spawn_blocking(move || {
            let (svc, status, err) = if demo {
                // Demo: pretend every secret is saved so the setup screen can be exercised
                // (Load remotes answers with canned remotes; Save answers demo_mode).
                (
                    ac_bar::demo::service(),
                    SecretStatus::all(SecretState::Set),
                    None,
                )
            } else {
                build_real_service()
            };
            let _ = proxy.send_event(UserEvent::ServiceReady(gen, Arc::new(svc), status, err));
        });
    }

    fn on_service_ready(
        &mut self,
        gen: u64,
        svc: Arc<Service>,
        status: SecretStatus,
        err: Option<ErrorInfo>,
    ) {
        if gen != self.build_gen {
            return; // a newer build is on its way
        }
        if let Some(e) = &err {
            log(&format!("keychain_error code={e}"));
        }
        self.service = Some(svc);
        self.service_gen = gen;
        self.secret_status = status;
        self.keychain_error = err;
        // Setup opened before this build finished (or during a rebuild): refresh its
        // secret states without the user doing anything.
        if self.page.setup_open {
            self.setup_get();
        }
        self.request_snapshot();
    }

    /// Solid surface when vibrancy failed or the user reduced transparency; re-checked on
    /// every show since the setting can change while the app runs.
    fn sync_surface(&mut self) {
        let solid = self.vibrancy_failed || reduce_transparency();
        if self.page.init_sent && self.page.solid_sent != Some(solid) {
            self.run_js(&js_call("setSolidSurface", &[json!(solid)]));
            self.page.solid_sent = Some(solid);
        }
    }

    fn build_tray(&mut self, target: &EventLoopWindowTarget<UserEvent>) {
        let scale = target.primary_monitor().map_or(2.0, |m| m.scale_factor());
        let icon = if scale >= 2.0 {
            decode_icon(ICON_2X, 2.0)
        } else {
            decode_icon(ICON_1X, 1.0)
        };
        let quit = MenuItem::new(i18n::t(&self.locale, "tray.quit", &[]), true, None);
        let menu = Menu::new();
        if let Err(e) = menu.append(&quit) {
            log(&format!("menu_error {e}"));
        }
        let mut builder = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false);
        match icon {
            Some(icon) => builder = builder.with_icon_templated(icon),
            None => log("tray_icon_decode_failed"),
        }
        match builder.build() {
            Ok(tray) => {
                self.tray = Some(tray);
                self.quit_id = Some(quit.id().clone());
                log("tray_created");
            }
            Err(e) => log(&format!("tray_error {e}")),
        }
    }

    /// Gathers the inputs for `popover::locate_tray` (pure, tested). tao reports the cursor
    /// scaled by the primary monitor's factor, so dividing by it gives exact points; the
    /// cursor is only used for a click (it is then on the icon).
    fn locate(&self, rect: Option<tray_icon::Rect>, use_cursor: bool) -> (Rect, Rect) {
        let points = |m: &tao::monitor::MonitorHandle| {
            let s = m.scale_factor();
            let (p, z) = (m.position(), m.size());
            let frame = Rect {
                x: p.x as f64 / s,
                y: p.y as f64 / s,
                w: z.width as f64 / s,
                h: z.height as f64 / s,
            };
            (frame, s)
        };
        let monitors: Vec<(Rect, f64)> = self
            .window
            .available_monitors()
            .map(|m| points(&m))
            .collect();
        let primary = self.window.primary_monitor();
        let primary_scale = primary.as_ref().map_or(1.0, |m| m.scale_factor());
        let Some(r) = rect.filter(|r| r.size.width > 0) else {
            // No icon rect (debug show before layout): top center of the primary screen.
            let screen = primary
                .map(|p| points(&p).0)
                .or(monitors.first().map(|(f, _)| *f))
                .unwrap_or(popover::FALLBACK_SCREEN);
            let tray = Rect {
                x: screen.x + screen.w / 2.0 - 12.0,
                y: screen.y,
                w: 24.0,
                h: 24.0,
            };
            return (tray, screen);
        };
        let cursor = use_cursor
            .then(|| self.window.cursor_position().ok())
            .flatten()
            .map(|c| (c.x / primary_scale, c.y / primary_scale));
        let tray_px = Rect {
            x: r.position.x,
            y: r.position.y,
            w: r.size.width as f64,
            h: r.size.height as f64,
        };
        popover::locate_tray(tray_px, &monitors, cursor)
    }

    /// Sizes the window to the clamped content height and pins its top-left at `anchor`
    /// (setContentSize keeps the bottom edge, so the position is re-applied after it).
    fn apply_geometry(&self) {
        let h = popover::clamp_height(self.content_height, self.screen_height);
        self.window.set_inner_size(LogicalSize::new(WIDTH, h));
        self.window
            .set_outer_position(LogicalPosition::new(self.anchor.0, self.anchor.1));
        let bounds = wry::Rect {
            position: LogicalPosition::new(0.0, 0.0).into(),
            size: LogicalSize::new(WIDTH, h).into(),
        };
        if let Err(e) = self.webview.set_bounds(bounds) {
            log(&format!("bounds_error {e}"));
        }
    }

    fn show(&mut self, rect: Option<tray_icon::Rect>, from_click: bool) {
        let (tray, screen) = self.locate(rect, from_click);
        self.screen_height = screen.h;
        let h = popover::clamp_height(self.content_height, screen.h);
        self.anchor = popover::position_under(tray, Size { w: WIDTH, h }, screen);
        self.apply_geometry();
        self.window.set_visible(true);
        self.window.set_focus();
        let _ = self.webview.focus();
        if self.debug {
            let (x, y) = self.anchor;
            log(&format!("shown x={x} y={y} w={WIDTH} h={h}"));
        }
        self.sync_surface();
        // onShow replays the entrance and posts get_state, which refreshes the snapshot.
        self.run_js(&js_call("onShow", &[]));
    }

    fn hide(&mut self) {
        if self.window.is_visible() {
            self.window.set_visible(false);
            self.hidden_at = Some(Instant::now());
            self.page.setup_open = false;
            // Blur-hides start here, so the UI learns about them only through this call
            // (flush the pending temperature, stop timers).
            self.run_js(&js_call("onHide", &[]));
        }
    }

    fn toggle(&mut self, rect: tray_icon::Rect) {
        if self.window.is_visible() {
            self.hide();
        } else if self.hidden_at.is_none_or(|t| t.elapsed() > REOPEN_GUARD) {
            self.show(Some(rect), true);
        }
    }

    /// At most one snapshot in flight and one queued behind it.
    /// Before the first service is ready this is a no-op: `ServiceReady` requests one.
    fn request_snapshot(&mut self) {
        let Some(svc) = self.service.clone() else {
            return;
        };
        if self.snap_in_flight {
            self.snap_queued = true;
            return;
        }
        self.snap_in_flight = true;
        let (gen, proxy) = (self.service_gen, self.proxy.clone());
        self.rt.spawn(async move {
            // Always a reply, even if the snapshot panics: `snap_in_flight` must clear.
            let s = svc.clone();
            let views = guarded(async move { s.snapshot().await })
                .await
                .unwrap_or_else(|e| {
                    log(&format!("snapshot_error code={e}"));
                    svc.failed_views(&e)
                });
            let _ = proxy.send_event(UserEvent::Snapshot(gen, views));
        });
    }

    fn command(&mut self, ac: String, cmd: Command) {
        let proxy = self.proxy.clone();
        // Every path below ends in exactly one CommandOk/CommandFailed.
        self.cached_push.command_started();
        let Some(svc) = self.service.clone() else {
            let _ = proxy.send_event(UserEvent::CommandFailed(
                ac,
                err_info(ErrorCode::Io, "service_not_ready"),
            ));
            return;
        };
        let gen = self.service_gen;
        // Not gated by snapshots: Service serializes I/O per AC only.
        self.rt.spawn(async move {
            let a = ac.clone();
            let res = guarded(async move { svc.command(&a, cmd).await })
                .await
                .and_then(|r| r);
            let _ = proxy.send_event(match res {
                Ok(_) => UserEvent::CommandOk(gen),
                Err(e) => UserEvent::CommandFailed(ac, e),
            });
        });
    }

    /// After commands: refresh from the service cache (no device I/O, so no extra Midea
    /// session per click), once none is in flight. Live snapshots stay for show and Retry.
    fn on_command_done(&mut self, ok: bool) {
        if self.cached_push.command_finished(ok, self.snap_in_flight) {
            self.push_cached();
        }
    }

    fn push_cached(&mut self) {
        let Some(svc) = self.service.clone() else {
            return;
        };
        match svc.cached_views() {
            Some(views) => self.push_views(&views),
            // Some AC was never read (no view to show yet): read them all.
            None => self.request_snapshot(),
        }
    }

    fn push_views(&mut self, views: &[AcView]) {
        match serde_json::to_value(views) {
            Ok(v) => self.run_js(&js_call("onState", &[v])),
            Err(e) => log(&format!("serialize_error {e}")),
        }
        self.update_tray(views);
    }

    fn on_snapshot(&mut self, gen: u64, views: Vec<AcView>) {
        self.snap_in_flight = false;
        // Taken from a service that has since been replaced: stale names/ACs, drop it.
        if gen == self.service_gen {
            self.push_views(&views);
        }
        if self.cached_push.snapshot_landed() {
            self.push_cached();
        }
        if std::mem::take(&mut self.snap_queued) {
            self.request_snapshot();
        }
    }

    /// Quit: stop the runtime without waiting for blocking tasks (Midea sockets are async and
    /// are dropped either way).
    fn shutdown(&mut self) {
        if let Some(rt) = self.runtime.take() {
            rt.shutdown_background();
        }
    }

    fn update_tray(&self, views: &[AcView]) {
        let Some(tray) = &self.tray else { return };
        let ok: Vec<_> = views.iter().filter_map(|v| v.state.as_ref().ok()).collect();
        let on = ok.iter().filter(|s| s.power).count();
        // A bare number next to the icon; nothing when all are off.
        tray.set_title((on > 0).then(|| on.to_string()));
        let tooltip = (!ok.is_empty()).then(|| {
            let (count, total) = (on.to_string(), ok.len().to_string());
            i18n::t(
                &self.locale,
                &i18n::count_key("tray.tooltip", on),
                &[("count", &count), ("total", &total)],
            )
        });
        if let Err(e) = tray.set_tooltip(tooltip) {
            log(&format!("tooltip_error {e}"));
        }
    }

    fn send_init(&mut self) {
        let dict =
            |l: &Locale| serde_json::from_str::<Value>(i18n::dict_json(l)).unwrap_or(Value::Null);
        let solid = self.vibrancy_failed || reduce_transparency();
        let payload = json!({
            "locale": self.locale.tag(),
            "dict": dict(&self.locale),
            "fallbackDict": dict(&i18n::resolve("en")),
            "solidSurface": solid,
        });
        self.run_js(&js_call("onInit", &[payload]));
        self.page.init_sent = true;
        self.page.solid_sent = Some(solid);
    }

    fn setup_get(&self) {
        let (proxy, demo) = (self.proxy.clone(), self.demo);
        let (status, kerr) = (self.secret_status, self.keychain_error.clone());
        // File read only (the secret states come from the last service build).
        self.rt.spawn_blocking(move || {
            let (cfg, cfg_err) = if demo {
                (ac_bar::demo::config(), None)
            } else {
                load_config_for_setup()
            };
            let view = setup::view(&cfg, cfg_err.as_deref(), status, kerr.as_ref(), demo);
            let _ = proxy.send_event(UserEvent::Call("onSetup", vec![view]));
        });
    }

    fn setup_load_remotes(&self, req: setup::RemotesRequest) {
        let (proxy, demo) = (self.proxy.clone(), self.demo);
        self.rt.spawn(async move {
            let res = if demo {
                tokio::time::sleep(Duration::from_millis(700)).await;
                Ok(ac_bar::demo::remotes())
            } else {
                // Keychain (blank fields) on a blocking thread, then the network calls.
                let creds = tokio::task::spawn_blocking(move || {
                    let current = load_config_for_setup().0.tuya.base_url;
                    setup::remote_creds(&req, Some(&current))
                })
                .await
                .unwrap_or_else(|_| Err(err_info(ErrorCode::Io, "task_failed")));
                match creds {
                    Ok((creds, hubs)) => setup::list_remotes(&creds, &hubs).await,
                    Err(e) => Err(e),
                }
            };
            if let Err(e) = &res {
                log(&format!("load_remotes_error code={e}"));
            }
            let _ = proxy.send_event(UserEvent::Call("onRemotes", vec![result_json(res)]));
        });
    }

    fn setup_save(&self, mut req: setup::SaveRequest) {
        let proxy = self.proxy.clone();
        if let Err(e) = setup::use_cloud_keys(&mut req, self.cloud.pending(), Instant::now()) {
            log(&format!("setup_error code={e}"));
            let r: Result<(), _> = Err(e);
            let _ = proxy.send_event(UserEvent::Call("onSetupResult", vec![result_json(r)]));
            return;
        }
        if self.demo {
            let r: Result<(), _> = Err(err_info(ErrorCode::Invalid, "demo_mode"));
            let _ = proxy.send_event(UserEvent::Call("onSetupResult", vec![result_json(r)]));
            return;
        }
        self.rt.spawn_blocking(move || {
            let res = Config::default_path()
                .map_err(|e| err_info(ErrorCode::Io, &e.to_string()))
                .and_then(|path| setup::save(&path, req));
            let saved = res.is_ok();
            match &res {
                Ok(cfg) => log(&format!("setup_saved acs={}", cfg.acs.len())),
                Err(e) => log(&format!("setup_error code={e}")),
            }
            let reply = result_json(res.map(|_| true));
            let _ = proxy.send_event(UserEvent::Call("onSetupResult", vec![reply]));
            // A failed save (e.g. Keychain denied) must not trigger a rebuild: no second prompt.
            if saved {
                let _ = proxy.send_event(UserEvent::Rebuild);
            }
        });
    }

    /// Login item calls may block on XPC: always on a blocking thread, reply `onLoginItem`.
    fn login_item(&self, enabled: Option<bool>) {
        let (proxy, item) = (self.proxy.clone(), self.login_item.clone());
        self.rt.spawn_blocking(move || {
            let reply = match enabled {
                Some(on) => login_item::set_reply(item.as_ref(), on),
                None => login_item::reply(item.as_ref()),
            };
            if let Some(e) = reply.get("err").filter(|e| !e.is_null()) {
                log(&format!("login_item_error detail={}", e["detail"]));
            }
            let _ = proxy.send_event(UserEvent::Call("onLoginItem", vec![reply]));
        });
    }

    fn onboarding_get(&self) {
        let proxy = self.proxy.clone();
        if self.demo {
            let reply = json!({ "done": self.demo_onboarding_done });
            let _ = proxy.send_event(UserEvent::Call("onOnboarding", vec![reply]));
            return;
        }
        self.rt.spawn_blocking(move || {
            // An unreadable file counts as done: never trap the user in the welcome screens.
            let done = Prefs::load(&Prefs::default_path()).map_or(true, |p| p.onboarding_done);
            let _ = proxy.send_event(UserEvent::Call(
                "onOnboarding",
                vec![json!({ "done": done })],
            ));
        });
    }

    fn onboarding_complete(&mut self) {
        if self.demo {
            self.demo_onboarding_done = true;
            return;
        }
        self.rt.spawn_blocking(|| {
            let prefs = Prefs {
                onboarding_done: true,
            };
            if let Err(e) = prefs.save(&Prefs::default_path()) {
                log(&format!("prefs_error code={e}"));
            }
        });
    }

    /// One harmless local network operation (an mDNS multicast question, never a connection to a
    /// device) so macOS shows its Local Network alert. Demo mode never touches the network.
    fn local_network_probe(&self) {
        let (proxy, demo) = (self.proxy.clone(), self.demo);
        self.rt.spawn(async move {
            let res = if demo {
                tokio::time::sleep(Duration::from_millis(800)).await;
                Ok(ac_bar::net::ProbeOutcome::Asked)
            } else {
                tokio::task::spawn_blocking(|| {
                    let sources = ac_bar::net::probe_sources(&ac_bar::net::list_interfaces());
                    ac_bar::net::local_network_probe(&sources)
                })
                .await
                .unwrap_or(Err(ErrorInfo {
                    code: ErrorCode::Io,
                    detail: None,
                }))
            };
            if let Err(e) = &res {
                log(&format!("probe_error code={e}"));
            }
            let _ = proxy.send_event(UserEvent::Call("onProbe", vec![result_json(res)]));
        });
    }

    /// Midea LAN discovery: one UDP broadcast scan (bounded by `discovery::WINDOW`) on a blocking
    /// thread. Never a TCP connection to a unit. Logs counts and codes only, never identifiers.
    fn discover_midea(&mut self, id: u32) {
        if self.discovering {
            log("discover_busy");
            return self.run_js(&js_call("onDiscovered", &[ipc::scan_busy(id)]));
        }
        self.discovering = true;
        let (proxy, demo) = (self.proxy.clone(), self.demo);
        self.rt.spawn(async move {
            let res = if demo {
                tokio::time::sleep(Duration::from_millis(1500)).await;
                Ok(ac_bar::demo::discovered())
            } else {
                tokio::task::spawn_blocking(|| {
                    ac_bar::discovery::scan_lan(ac_bar::discovery::WINDOW)
                })
                .await
                .unwrap_or_else(|_| Err(err_info(ErrorCode::Io, "task_failed")))
            };
            match &res {
                Ok(found) => log(&format!("discover_done found={}", found.len())),
                Err(e) => log(&format!("discover_error code={e}")),
            }
            let reply = ipc::scan_reply(id, res);
            let _ = proxy.send_event(UserEvent::ScanDone(Scan::Midea, reply));
        });
    }

    /// "Find my hubs": Keychain (blank fields) on a blocking thread, then the Tuya cloud.
    fn tuya_list_hubs(&mut self, req: setup::HubsRequest) {
        if self.listing_hubs {
            log("hubs_busy");
            return self.run_js(&js_call("onHubs", &[ipc::scan_busy(req.id)]));
        }
        let id = req.id;
        self.listing_hubs = true;
        let (proxy, demo) = (self.proxy.clone(), self.demo);
        self.rt.spawn(async move {
            let res = if demo {
                tokio::time::sleep(Duration::from_millis(900)).await;
                Ok(ac_bar::demo::hubs())
            } else {
                let creds = tokio::task::spawn_blocking(move || {
                    let current = load_config_for_setup().0.tuya.base_url;
                    setup::hub_creds(&req, Some(&current))
                })
                .await
                .unwrap_or_else(|_| Err(err_info(ErrorCode::Io, "task_failed")));
                match creds {
                    // Guarded: a panic still ends in a reply, so `listing_hubs` clears.
                    Ok(c) => guarded(async move { ac_bar::drivers::tuya_ir::list_hubs(&c).await })
                        .await
                        .and_then(|r| r),
                    Err(e) => Err(e),
                }
            };
            match &res {
                Ok(h) => log(&format!("hubs_done found={}", h.len())),
                Err(e) => log(&format!("hubs_error code={e}")),
            }
            let reply = ipc::scan_reply(id, res);
            let _ = proxy.send_event(UserEvent::ScanDone(Scan::Hubs, reply));
        });
    }

    /// "Get token and key": ask the Midea cloud for the unit's token and key (msmart-ng's public
    /// default account, or the user's own SmartHome account when given), confirm them with a
    /// handshake, and keep them in the pending slot for Save. The reply says only ok or why not.
    /// An own-account password lives in `req` and is wiped when it drops.
    fn midea_cloud_fetch(&mut self, req: FetchRequest) {
        let id = req.id;
        if !self.cloud.start(id) {
            log("cloud_busy");
            return self.run_js(&js_call("onMideaCloud", &[ipc::scan_busy(id)]));
        }
        let (proxy, demo) = (self.proxy.clone(), self.demo);
        let service = self.service.clone();
        self.rt.spawn(async move {
            let res = if demo {
                tokio::time::sleep(Duration::from_millis(1200)).await;
                // Demo: zero keys for the unit asked about (Save answers demo_mode); no network.
                midea_cloud::demo_keys(&req).ok_or(FetchError {
                    lan: false,
                    err: err_info(ErrorCode::Invalid, "device_id_invalid"),
                    regions: vec![],
                })
            } else {
                match req.check() {
                    Err(err) => Err(FetchError {
                        lan: false,
                        err,
                        regions: vec![],
                    }),
                    Ok((host, device_id, _)) => guarded(async move {
                        // A unit already saved has a slot: hold its I/O lock for the handshake
                        // so it never overlaps a refresh or command (one connection per unit).
                        let lock = service.as_ref().and_then(|s| s.midea_lock(device_id));
                        let verify = async move |k: &Keys| {
                            let _guard = match &lock {
                                Some(l) => Some(l.lock().await),
                                None => None,
                            };
                            let (token, key) = k.bytes();
                            MideaDriver::new(host, device_id, token, key)
                                .check_auth()
                                .await
                        };
                        let cloud = midea_cloud::Cloud::default();
                        // Checked above; `check` borrows `req`, so ask again inside the task.
                        let Ok((_, _, login)) = req.check() else {
                            return Err(FetchError {
                                lan: false,
                                err: err_info(ErrorCode::Invalid, "config_invalid"),
                                regions: vec![],
                            });
                        };
                        midea_cloud::fetch_keys(
                            &cloud,
                            login,
                            device_id,
                            verify,
                            midea_cloud::FETCH_TIMEOUT,
                        )
                        .await
                        .map(|k| (device_id, k))
                    })
                    .await
                    .unwrap_or_else(|err| {
                        Err(FetchError {
                            lan: false,
                            err,
                            regions: vec![],
                        })
                    }),
                }
            };
            if let Err(e) = &res {
                // Region codes and the final error token only: never message text or secrets.
                log(&format!(
                    "cloud_error lan={} code={} regions={}",
                    e.lan,
                    e.err,
                    e.regions.join(",")
                ));
            }
            let _ = proxy.send_event(UserEvent::CloudDone(id, res));
        });
    }

    fn on_cloud_done(&mut self, id: u32, res: Result<(u64, Keys), FetchError>) {
        // `None`: setup was closed (or the page reloaded) meanwhile; drop it, say nothing.
        let Some((reply, gen)) = self.cloud.done(id, res, Instant::now()) else {
            return;
        };
        if let Some(gen) = gen {
            log("cloud_done");
            let proxy = self.proxy.clone();
            self.rt.spawn(async move {
                tokio::time::sleep(midea_cloud::PENDING_TTL).await;
                let _ = proxy.send_event(UserEvent::CloudExpire(gen));
            });
        }
        self.run_js(&js_call("onMideaCloud", &[reply]));
    }

    fn on_scan_done(&mut self, scan: Scan, reply: Value) {
        let func = match scan {
            Scan::Midea => {
                self.discovering = false;
                "onDiscovered"
            }
            Scan::Hubs => {
                self.listing_hubs = false;
                "onHubs"
            }
        };
        self.run_js(&js_call(func, &[reply]));
    }

    fn on_ipc(&mut self, raw: &str, target: &EventLoopWindowTarget<UserEvent>) {
        let msg = match ipc::parse(raw) {
            Ok(m) => m,
            Err(e) => return log(&format!("ipc_rejected code={e} len={}", raw.len())),
        };
        if self.debug {
            match &msg {
                IpcMsg::Resize { height } => log(&format!("ipc resize height={height}")),
                m => log(&format!("ipc {}", m.kind())),
            }
        }
        match msg {
            IpcMsg::GetState => {
                if !self.page.init_sent {
                    self.send_init();
                }
                self.request_snapshot();
            }
            IpcMsg::Command { ac, cmd } => self.command(ac, cmd),
            IpcMsg::SetupGet => {
                self.page.setup_open = true;
                self.setup_get();
            }
            IpcMsg::SetupClose => {
                self.page.setup_open = false;
                self.cloud.forget();
            }
            IpcMsg::SetupLoadRemotes(req) => self.setup_load_remotes(req),
            IpcMsg::SetupSave(req) => self.setup_save(req),
            IpcMsg::LoginItemGet => self.login_item(None),
            IpcMsg::LoginItemSet(req) => self.login_item(Some(req.enabled)),
            IpcMsg::LoginItemOpenSettings => {
                let item = self.login_item.clone();
                self.rt.spawn_blocking(move || item.open_settings());
            }
            IpcMsg::OnboardingGet => self.onboarding_get(),
            IpcMsg::OnboardingComplete => self.onboarding_complete(),
            IpcMsg::LocalNetworkProbe => self.local_network_probe(),
            IpcMsg::DiscoverMidea(req) => self.discover_midea(req.id),
            IpcMsg::TuyaListHubs(req) => self.tuya_list_hubs(req),
            IpcMsg::MideaCloudFetch(req) => self.midea_cloud_fetch(req),
            IpcMsg::Hide => {
                self.hide();
                // Give keyboard focus back to the app that had it before the popover.
                target.hide_application();
            }
            IpcMsg::Resize { height } => {
                self.content_height = height;
                if self.window.is_visible() {
                    self.apply_geometry();
                }
            }
        }
    }
}

fn main() {
    if std::env::args().nth(1).as_deref() == Some("diagnose") {
        std::process::exit(ac_bar::diagnose::main());
    }
    let demo = std::env::args().skip(1).any(|a| a == "--demo");
    let debug = debug();
    let locale = i18n::detect();
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("tokio runtime");
    let mut event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    // Menu bar only: no Dock icon, no Cmd-Tab entry.
    event_loop.set_activation_policy(ActivationPolicy::Accessory);
    let proxy = event_loop.create_proxy();

    let window = WindowBuilder::new()
        .with_decorations(false)
        .with_transparent(true)
        .with_resizable(false)
        .with_visible(false)
        .with_always_on_top(true)
        .with_visible_on_all_workspaces(true)
        .with_inner_size(LogicalSize::new(WIDTH, INITIAL_HEIGHT))
        .build(&event_loop)
        .expect("popover window");

    let ipc_proxy = proxy.clone();
    let (load_proxy, crash_proxy) = (proxy.clone(), proxy.clone());
    // build_as_child keeps tao's content view in place, so the vibrancy view added below
    // lands in the live view hierarchy (`build` would replace the window's contentView).
    let webview = WebViewBuilder::new()
        .with_transparent(true)
        .with_accept_first_mouse(true)
        .with_custom_protocol(SCHEME.into(), |_id, req| serve(req.uri().path()))
        .with_navigation_handler(|url| url.starts_with(ORIGIN))
        .with_ipc_handler(move |req| {
            let _ = ipc_proxy.send_event(UserEvent::Ipc(req.into_body()));
        })
        .with_on_page_load_handler(move |ev, _url| {
            let _ = load_proxy.send_event(match ev {
                PageLoadEvent::Started => UserEvent::PageStarted,
                PageLoadEvent::Finished => UserEvent::PageFinished,
            });
        })
        // WKWebView's content process can die (memory pressure, crash): the page would stay blank.
        .with_on_web_content_process_terminate_handler(move || {
            let _ = crash_proxy.send_event(UserEvent::WebContentTerminated);
        })
        .with_url(format!("{ORIGIN}index.html"))
        .build_as_child(&window)
        .expect("webview");
    let vibrancy_failed = match apply_vibrancy(
        &window,
        NSVisualEffectMaterial::Popover,
        // Active: stay vibrant even before the window becomes key.
        Some(NSVisualEffectState::Active),
        Some(CORNER_RADIUS),
    ) {
        Ok(()) => false,
        Err(e) => {
            // The translucent CSS surface would be unreadable without the blur behind it.
            log(&format!("vibrancy_error {e}"));
            true
        }
    };

    let p = proxy.clone();
    TrayIconEvent::set_event_handler(Some(move |e| {
        let _ = p.send_event(UserEvent::Tray(e));
    }));
    let p = proxy.clone();
    MenuEvent::set_event_handler(Some(Arc::new(move |e| {
        let _ = p.send_event(UserEvent::Menu(e));
    })));
    if let Some(ms) = std::env::var("AC_BAR_EXIT_AFTER_MS")
        .ok()
        .and_then(|v| v.parse().ok())
    {
        let p = proxy.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(ms));
            let _ = p.send_event(UserEvent::Exit);
        });
    }

    let mut app = App {
        locale,
        demo,
        service: None,
        service_gen: 0,
        build_gen: 0,
        secret_status: SecretStatus::default(),
        keychain_error: None,
        vibrancy_failed,
        page: PageState::default(),
        _app_menu: None,
        rt: rt.handle().clone(),
        runtime: Some(rt),
        proxy,
        window,
        webview,
        tray: None,
        quit_id: None,
        content_height: INITIAL_HEIGHT,
        anchor: (0.0, 0.0),
        screen_height: 900.0,
        hidden_at: None,
        snap_in_flight: false,
        snap_queued: false,
        cached_push: CachedPush::default(),
        debug,
        login_item: if demo {
            Arc::new(FakeLoginItem::new(LoginItemStatus::NotRegistered))
        } else {
            Arc::new(SystemLoginItem::new())
        },
        demo_onboarding_done: true,
        discovering: false,
        listing_hubs: false,
        cloud: CloudFlow::default(),
    };
    log(if demo {
        "started mode=demo"
    } else {
        "started mode=normal"
    });
    // Never on the main thread: the Keychain may block on an access prompt.
    app.spawn_build();

    event_loop.run(move |event, target, control_flow| {
        *control_flow = ControlFlow::Wait;
        match event {
            // tray-icon must be created on the main thread once the loop is running.
            Event::NewEvents(StartCause::Init) => {
                app.build_tray(target);
                app.build_app_menu();
                // The tray count follows the first snapshot, requested by ServiceReady.
                // No Dock icon: on the very first launch, open the popover so the welcome
                // screens are seen. Delayed so the page has loaded and the status item has been
                // laid out; the prefs file is read on that thread, not here.
                let (p, demo) = (app.proxy.clone(), app.demo);
                let forced = std::env::var_os("AC_BAR_SHOW_ON_START").is_some();
                std::thread::spawn(move || {
                    let first_run = !demo
                        && Prefs::load(&Prefs::default_path()).is_ok_and(|p| !p.onboarding_done);
                    if first_run || forced {
                        std::thread::sleep(Duration::from_millis(1500));
                        let _ = p.send_event(UserEvent::DebugShow);
                    }
                });
            }
            Event::WindowEvent {
                event: WindowEvent::Focused(focused),
                ..
            } => {
                if app.debug {
                    log(&format!("focused={focused}"));
                }
                if !focused {
                    app.hide();
                }
            }
            Event::UserEvent(e) => match e {
                UserEvent::Tray(TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    rect,
                    ..
                }) => app.toggle(rect),
                UserEvent::Tray(_) => {}
                UserEvent::Menu(m) => {
                    if app.quit_id.as_ref() == Some(m.id()) {
                        app.shutdown();
                        *control_flow = ControlFlow::Exit;
                    }
                }
                UserEvent::Ipc(raw) => app.on_ipc(&raw, target),
                UserEvent::Snapshot(gen, views) => app.on_snapshot(gen, views),
                UserEvent::ServiceReady(gen, svc, status, err) => {
                    app.on_service_ready(gen, svc, status, err)
                }
                UserEvent::Rebuild => {
                    // Saved: the fetched keys are in the Keychain now.
                    app.cloud.saved();
                    app.spawn_build();
                }
                UserEvent::Call(func, args) => app.run_js(&js_call(func, &args)),
                // A command on a replaced service has nothing to push.
                UserEvent::CommandOk(gen) => app.on_command_done(gen == app.service_gen),
                UserEvent::PageStarted => {
                    // A new page knows nothing about keys fetched by the old one.
                    app.page.on_page_started();
                    app.cloud.forget();
                }
                UserEvent::PageFinished => {
                    // The page posts get_state itself, which re-sends onInit.
                    if PageState::show_after_load(app.window.is_visible()) {
                        app.run_js(&js_call("onShow", &[]));
                    }
                }
                UserEvent::WebContentTerminated => {
                    log("web_content_terminated");
                    if let Err(e) = app.webview.reload() {
                        log(&format!("reload_error {e}"));
                    }
                }
                UserEvent::CommandFailed(ac, err) => {
                    let err = serde_json::to_value(&err).unwrap_or(Value::Null);
                    app.run_js(&js_call("onError", &[json!(ac), err]));
                    app.on_command_done(false);
                }
                UserEvent::ScanDone(scan, reply) => app.on_scan_done(scan, reply),
                UserEvent::CloudDone(id, res) => app.on_cloud_done(id, res),
                UserEvent::CloudExpire(gen) => {
                    app.cloud.expire(gen);
                    log("cloud_keys_expired");
                }
                UserEvent::DebugShow => {
                    let rect = app.tray.as_ref().and_then(TrayIcon::rect);
                    app.show(rect, false);
                }
                UserEvent::Exit => {
                    log("exit");
                    app.shutdown();
                    *control_flow = ControlFlow::Exit;
                }
            },
            _ => {}
        }
    });
}
