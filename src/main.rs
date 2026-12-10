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
//! Flags: `--demo` (fake in-memory ACs). Env: `AC_BAR_EXIT_AFTER_MS=<n>` exits after n ms,
//! `AC_BAR_SHOW_ON_START=1` opens the popover at launch, `AC_BAR_DEBUG=1` logs IPC/focus
//! events (message kinds and sizes only, never payloads).
use ac_bar::config::Config;
use ac_bar::i18n::{self, Locale};
use ac_bar::ipc::{self, js_call, IpcMsg};
use ac_bar::model::{Command, ErrorInfo};
use ac_bar::popover::{self, Rect, Size, WIDTH};
use ac_bar::service::{AcView, Service};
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
use tray_icon::menu::{Menu, MenuEvent, MenuId, MenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use window_vibrancy::{apply_vibrancy, NSVisualEffectMaterial, NSVisualEffectState};
use wry::http::{header, Response, StatusCode};
use wry::{WebView, WebViewBuilder};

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
    Snapshot(Vec<AcView>),
    CommandFailed(String, ErrorInfo),
    CommandOk,
    DebugShow,
    Exit,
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
    Service::with_backends(Config { acs: vec![] }, HashMap::new())
}

/// Normal mode. A missing or invalid config yields an empty list for now (guided setup is
/// a later task); the problem is logged as a code, never with file contents or secrets.
fn real_service() -> Service {
    match Config::load(&Config::default_path()) {
        Ok(cfg) => Service::from_config(&cfg).unwrap_or_else(|e| {
            log(&format!("service_error code={e}"));
            empty_service()
        }),
        Err(e) => {
            log(&format!("config_error code={e}"));
            empty_service()
        }
    }
}

fn decode_icon(bytes: &[u8], scale: f64) -> Option<Icon> {
    let mut reader = png::Decoder::new(std::io::Cursor::new(bytes)).read_info().ok()?;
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
    service: Arc<Service>,
    /// One network operation at a time: the Midea device accepts a single connection.
    net: Arc<tokio::sync::Mutex<()>>,
    rt: tokio::runtime::Runtime,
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
    init_sent: bool,
    snap_in_flight: bool,
    snap_queued: bool,
    debug: bool,
}

impl App {
    /// Runs a `window.acbar.*` call. Only ever given output of `ipc::js_call`, which emits
    /// every argument as a serde_json literal: no untrusted text is spliced into code.
    fn run_js(&self, js: &str) {
        if let Err(e) = self.webview.evaluate_script(js) {
            log(&format!("eval_error {e}"));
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

    /// Tray rect (physical pixels of its own screen) -> logical tray rect + logical screen
    /// frame. Each monitor has its own scale, so "divide by each scale and see which frame
    /// contains it" is ambiguous with mixed DPI (a 1x external at x=2000 halves into a 2x main
    /// display). The cursor disambiguates: on a click it is on the icon, and tao reports it
    /// scaled by the primary monitor's factor, so it converts back to points exactly.
    fn locate(&self, rect: Option<tray_icon::Rect>, use_cursor: bool) -> (Rect, Rect) {
        let monitors: Vec<_> = self.window.available_monitors().collect();
        let frame = |m: &tao::monitor::MonitorHandle| {
            let s = m.scale_factor();
            let (p, z) = (m.position(), m.size());
            Rect {
                x: p.x as f64 / s,
                y: p.y as f64 / s,
                w: z.width as f64 / s,
                h: z.height as f64 / s,
            }
        };
        let tray_in = |r: &tray_icon::Rect, m: &tao::monitor::MonitorHandle| {
            let s = m.scale_factor();
            let tray = Rect {
                x: r.position.x / s,
                y: r.position.y / s,
                w: r.size.width as f64 / s,
                h: r.size.height as f64 / s,
            };
            let screen = frame(m);
            let inside = tray.w > 0.0 && screen.contains(tray.x + tray.w / 2.0, tray.y + tray.h / 2.0);
            inside.then_some((tray, screen))
        };
        if let Some(r) = rect {
            let primary_scale = self.window.primary_monitor().map_or(1.0, |m| m.scale_factor());
            let under_cursor = self
                .window
                .cursor_position()
                .ok()
                .filter(|_| use_cursor)
                .and_then(|c| self.window.monitor_from_point(c.x / primary_scale, c.y / primary_scale));
            if let Some(found) = under_cursor.as_ref().and_then(|m| tray_in(&r, m)) {
                return found;
            }
            if let Some(found) = monitors.iter().find_map(|m| tray_in(&r, m)) {
                return found;
            }
        }
        // No usable rect: top center of the primary screen.
        let screen = self
            .window
            .primary_monitor()
            .or_else(|| monitors.first().cloned())
            .map_or(Rect { x: 0.0, y: 0.0, w: 1440.0, h: 900.0 }, |m| frame(&m));
        let tray = Rect {
            x: screen.x + screen.w / 2.0 - 12.0,
            y: screen.y,
            w: 24.0,
            h: 24.0,
        };
        (tray, screen)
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
        // onShow replays the entrance and posts get_state, which refreshes the snapshot.
        self.run_js(&js_call("onShow", &[]));
    }

    fn hide(&mut self) {
        if self.window.is_visible() {
            self.window.set_visible(false);
            self.hidden_at = Some(Instant::now());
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
    fn request_snapshot(&mut self) {
        if self.snap_in_flight {
            self.snap_queued = true;
            return;
        }
        self.snap_in_flight = true;
        let (svc, net, proxy) = (self.service.clone(), self.net.clone(), self.proxy.clone());
        self.rt.spawn(async move {
            let views = {
                let _gate = net.lock().await;
                svc.snapshot().await
            };
            let _ = proxy.send_event(UserEvent::Snapshot(views));
        });
    }

    fn command(&self, ac: String, cmd: Command) {
        let (svc, net, proxy) = (self.service.clone(), self.net.clone(), self.proxy.clone());
        self.rt.spawn(async move {
            let res = {
                let _gate = net.lock().await;
                svc.command(&ac, cmd).await
            };
            let _ = proxy.send_event(match res {
                Ok(_) => UserEvent::CommandOk,
                Err(e) => UserEvent::CommandFailed(ac, e),
            });
        });
    }

    fn on_snapshot(&mut self, views: Vec<AcView>) {
        self.snap_in_flight = false;
        match serde_json::to_value(&views) {
            Ok(v) => self.run_js(&js_call("onState", &[v])),
            Err(e) => log(&format!("serialize_error {e}")),
        }
        self.update_tray(&views);
        if std::mem::take(&mut self.snap_queued) {
            self.request_snapshot();
        }
    }

    fn update_tray(&self, views: &[AcView]) {
        let Some(tray) = &self.tray else { return };
        let ok: Vec<_> = views.iter().filter_map(|v| v.state.as_ref().ok()).collect();
        let on = ok.iter().filter(|s| s.power).count();
        // A bare number next to the icon; nothing when all are off.
        tray.set_title((on > 0).then(|| on.to_string()));
        let tooltip = (!ok.is_empty()).then(|| {
            let key = if on == 1 { "tray.tooltip_one" } else { "tray.tooltip" };
            let (count, total) = (on.to_string(), ok.len().to_string());
            i18n::t(&self.locale, key, &[("count", &count), ("total", &total)])
        });
        if let Err(e) = tray.set_tooltip(tooltip) {
            log(&format!("tooltip_error {e}"));
        }
    }

    fn send_init(&mut self) {
        let dict = |l: &Locale| serde_json::from_str::<Value>(i18n::dict_json(l)).unwrap_or(Value::Null);
        let payload = json!({
            "locale": self.locale.tag(),
            "dict": dict(&self.locale),
            "fallbackDict": dict(&i18n::resolve("en")),
        });
        self.run_js(&js_call("onInit", &[payload]));
        self.init_sent = true;
    }

    fn on_ipc(&mut self, raw: &str, target: &EventLoopWindowTarget<UserEvent>) {
        let msg = match ipc::parse(raw) {
            Ok(m) => m,
            Err(e) => return log(&format!("ipc_rejected code={e} len={}", raw.len())),
        };
        if self.debug {
            let kind = match &msg {
                IpcMsg::GetState => "get_state".to_string(),
                IpcMsg::Command { .. } => "command".to_string(),
                IpcMsg::OpenSettings => "open_settings".to_string(),
                IpcMsg::Hide => "hide".to_string(),
                IpcMsg::Resize { height } => format!("resize height={height}"),
            };
            log(&format!("ipc {kind}"));
        }
        match msg {
            IpcMsg::GetState => {
                if !self.init_sent {
                    self.send_init();
                }
                self.request_snapshot();
            }
            IpcMsg::Command { ac, cmd } => self.command(ac, cmd),
            // ponytail: settings window arrives with the guided setup (Task 9).
            IpcMsg::OpenSettings => log("open_settings_unavailable"),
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
    let demo = std::env::args().skip(1).any(|a| a == "--demo");
    let debug = debug();
    let locale = i18n::detect();
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("tokio runtime");
    let service = {
        let _rt = rt.enter();
        if demo {
            ac_bar::demo::service()
        } else {
            real_service()
        }
    };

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
        .with_url(format!("{ORIGIN}index.html"))
        .build_as_child(&window)
        .expect("webview");
    if let Err(e) = apply_vibrancy(
        &window,
        NSVisualEffectMaterial::Popover,
        // Active: stay vibrant even before the window becomes key.
        Some(NSVisualEffectState::Active),
        Some(CORNER_RADIUS),
    ) {
        log(&format!("vibrancy_error {e}"));
    }

    let p = proxy.clone();
    TrayIconEvent::set_event_handler(Some(move |e| {
        let _ = p.send_event(UserEvent::Tray(e));
    }));
    let p = proxy.clone();
    MenuEvent::set_event_handler(Some(Arc::new(move |e| {
        let _ = p.send_event(UserEvent::Menu(e));
    })));
    if let Some(ms) = std::env::var("AC_BAR_EXIT_AFTER_MS").ok().and_then(|v| v.parse().ok()) {
        let p = proxy.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(ms));
            let _ = p.send_event(UserEvent::Exit);
        });
    }

    let mut app = App {
        locale,
        service: Arc::new(service),
        net: Arc::default(),
        rt,
        proxy,
        window,
        webview,
        tray: None,
        quit_id: None,
        content_height: INITIAL_HEIGHT,
        anchor: (0.0, 0.0),
        screen_height: 900.0,
        hidden_at: None,
        init_sent: false,
        snap_in_flight: false,
        snap_queued: false,
        debug,
    };
    log(if demo { "started mode=demo" } else { "started mode=normal" });

    event_loop.run(move |event, target, control_flow| {
        *control_flow = ControlFlow::Wait;
        match event {
            // tray-icon must be created on the main thread once the loop is running.
            Event::NewEvents(StartCause::Init) => {
                app.build_tray(target);
                app.request_snapshot(); // tray count
                if std::env::var_os("AC_BAR_SHOW_ON_START").is_some() {
                    // Delayed so the page has loaded and the status item has been laid out.
                    let p = app.proxy.clone();
                    std::thread::spawn(move || {
                        std::thread::sleep(Duration::from_millis(1500));
                        let _ = p.send_event(UserEvent::DebugShow);
                    });
                }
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
                        *control_flow = ControlFlow::Exit;
                    }
                }
                UserEvent::Ipc(raw) => app.on_ipc(&raw, target),
                UserEvent::Snapshot(views) => app.on_snapshot(views),
                UserEvent::CommandOk => app.request_snapshot(),
                UserEvent::CommandFailed(ac, err) => {
                    let err = serde_json::to_value(&err).unwrap_or(Value::Null);
                    app.run_js(&js_call("onError", &[json!(ac), err]));
                }
                UserEvent::DebugShow => {
                    let rect = app.tray.as_ref().and_then(TrayIcon::rect);
                    app.show(rect, false);
                }
                UserEvent::Exit => {
                    log("exit");
                    *control_flow = ControlFlow::Exit;
                }
            },
            _ => {}
        }
    });
}
