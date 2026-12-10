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
    let x = if right < left { screen.x } else { centered.min(right).max(left) };
    let y = (tray.y + tray.h + GAP).max(screen.y);
    (x, y)
}

/// Window height for a requested content height: 200..=min(700, screen - margin), whole
/// points. Never panics, even on screens shorter than the minimum.
pub fn clamp_height(requested: f64, screen_height: f64) -> f64 {
    let max = MAX_HEIGHT.min(screen_height - SCREEN_MARGIN).max(MIN_HEIGHT);
    if requested.is_nan() {
        return MIN_HEIGHT;
    }
    requested.ceil().min(max).max(MIN_HEIGHT)
}
