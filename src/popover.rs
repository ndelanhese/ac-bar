//! Popover geometry. Everything is in logical points, global coordinates with the origin at
//! the top-left of the main display and y growing down (tao's and tray-icon's convention).
//! Other displays can have negative origins.

pub const WIDTH: f64 = 340.0;
pub const MIN_HEIGHT: f64 = 200.0;
pub const MAX_HEIGHT: f64 = 700.0;
/// Space kept free below the popover (Dock, breathing room) when the screen is short.
pub const SCREEN_MARGIN: f64 = 80.0;
/// Distance kept from the left/right screen edges.
pub const EDGE: f64 = 8.0;
/// Gap between the menu bar icon and the popover.
pub const GAP: f64 = 4.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Size {
    pub w: f64,
    pub h: f64,
}

impl Rect {
    pub fn contains(&self, x: f64, y: f64) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }
}

/// Top-left corner for a window of `win` size centered under `tray`, kept `EDGE` points
/// inside `screen` horizontally. Vertically it always hangs under the icon (the height is
/// clamped separately by `clamp_height`), never above the screen top.
pub fn position_under(tray: Rect, win: Size, screen: Rect) -> (f64, f64) {
    let centered = tray.x + tray.w / 2.0 - win.w / 2.0;
    let right = screen.x + screen.w - win.w - EDGE;
    let left = screen.x + EDGE;
    // min then max (not f64::clamp, which panics when the screen is narrower than the window)
    let x = if right < left {
        screen.x
    } else {
        centered.min(right).max(left)
    };
    let y = (tray.y + tray.h + GAP).max(screen.y);
    (x, y)
}

/// Window height for a requested content height: 200..=min(700, screen - margin), whole
/// points. Never panics, even on screens shorter than the minimum.
pub fn clamp_height(requested: f64, screen_height: f64) -> f64 {
    let max = MAX_HEIGHT
        .min(screen_height - SCREEN_MARGIN)
        .max(MIN_HEIGHT);
    if requested.is_nan() {
        return MIN_HEIGHT;
    }
    requested.ceil().min(max).max(MIN_HEIGHT)
}

/// Screen assumed when no display is known at all.
pub const FALLBACK_SCREEN: Rect = Rect {
    x: 0.0,
    y: 0.0,
    w: 1440.0,
    h: 900.0,
};

/// Finds the display that holds the menu bar icon and converts the icon's rect to points.
///
/// - `tray_px`: icon rect in physical pixels of its own display (tray-icon's `Click.rect`).
/// - `monitors`: `(frame in points, backing scale)` per display.
/// - `cursor_pts`: cursor in points, when the show comes from a click (it is on the icon).
///
/// Rule: the display containing the cursor; else the first display whose frame contains the
/// icon's center once converted with THAT display's scale; else the first display. With
/// mixed DPI the rect alone can be ambiguous (1x external at 2000 px = 1000 pt on a 2x main),
/// so without a cursor the first listed match wins. No displays: `FALLBACK_SCREEN` at scale
/// 1. A non-finite or non-positive scale counts as 1. Returns (icon in points, screen frame).
pub fn locate_tray(
    tray_px: Rect,
    monitors: &[(Rect, f64)],
    cursor_pts: Option<(f64, f64)>,
) -> (Rect, Rect) {
    let convert = |s: f64| {
        let s = if s.is_finite() && s > 0.0 { s } else { 1.0 };
        Rect {
            x: tray_px.x / s,
            y: tray_px.y / s,
            w: tray_px.w / s,
            h: tray_px.h / s,
        }
    };
    let by_cursor =
        cursor_pts.and_then(|(cx, cy)| monitors.iter().find(|(f, _)| f.contains(cx, cy)));
    let by_center = || {
        monitors.iter().find(|(f, s)| {
            let t = convert(*s);
            f.contains(t.x + t.w / 2.0, t.y + t.h / 2.0)
        })
    };
    match by_cursor.or_else(by_center).or(monitors.first()) {
        Some((frame, scale)) => (convert(*scale), *frame),
        None => (convert(1.0), FALLBACK_SCREEN),
    }
}

/// What the host has told the page currently loaded in the web view. A new page (first load,
/// or a reload after the web content process died) knows none of it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PageState {
    /// `onInit` (locale, dictionaries) was sent.
    pub init_sent: bool,
    /// Last `setSolidSurface` value sent.
    pub solid_sent: Option<bool>,
    /// The setup view is showing: re-send `onSetup` when a service build finishes.
    pub setup_open: bool,
}

impl PageState {
    /// A page started loading: nothing has been sent to it yet.
    pub fn on_page_started(&mut self) {
        *self = Self::default();
    }

    /// A page finished loading while the popover is visible: it needs `onShow` (its content
    /// stays invisible until the entrance plays).
    pub fn show_after_load(visible: bool) -> bool {
        visible
    }
}

/// When the host pushes cached views after commands. A push replaces the UI's rows wholesale,
/// so it waits until no command is in flight (else it would revert another AC's optimistic
/// edit) and until an in-flight snapshot (which may predate the command) has landed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CachedPush {
    in_flight: u32,
    due: bool,
}

impl CachedPush {
    pub fn command_started(&mut self) {
        self.in_flight += 1;
    }

    /// A command finished (`ok`: it changed state). True = push cached views now.
    pub fn command_finished(&mut self, ok: bool, snapshot_in_flight: bool) -> bool {
        self.in_flight = self.in_flight.saturating_sub(1);
        self.due |= ok;
        !snapshot_in_flight && self.take()
    }

    /// A snapshot landed. True = push cached views now (a push deferred by it is due).
    pub fn snapshot_landed(&mut self) -> bool {
        self.take()
    }

    fn take(&mut self) -> bool {
        let ready = self.due && self.in_flight == 0;
        if ready {
            self.due = false;
        }
        ready
    }
}
