use ac_bar::popover::{
    clamp_height, locate_tray, position_under, Rect, Size, EDGE, FALLBACK_SCREEN, GAP, MAX_HEIGHT,
    MIN_HEIGHT, WIDTH,
};

const WIN: Size = Size { w: WIDTH, h: 300.0 };

fn screen(x: f64, y: f64, w: f64, h: f64) -> Rect {
    Rect { x, y, w, h }
}

fn tray(x: f64, y: f64) -> Rect {
    Rect {
        x,
        y,
        w: 30.0,
        h: 24.0,
    }
}

// [RF 4]
#[test]
fn popover_position_clamps_to_screen_edges() {
    let main = screen(0.0, 0.0, 1512.0, 982.0);

    // centered under an icon in the middle of the bar
    let (x, y) = position_under(tray(700.0, 0.0), WIN, main);
    assert_eq!(x, 715.0 - WIDTH / 2.0);
    assert_eq!(y, 24.0 + GAP);

    // icon near the right edge: pinned EDGE points inside the screen
    let (x, _) = position_under(tray(1490.0, 0.0), WIN, main);
    assert_eq!(x, 1512.0 - WIDTH - EDGE);

    // icon at the left edge
    let (x, _) = position_under(tray(0.0, 0.0), WIN, main);
    assert_eq!(x, EDGE);

    // external display left of and above the main one: negative origin is kept, not clamped to 0
    let ext = screen(-1920.0, -1080.0, 1920.0, 1080.0);
    let (x, y) = position_under(tray(-1910.0, -1080.0), WIN, ext);
    assert_eq!(x, -1920.0 + EDGE);
    assert_eq!(y, -1080.0 + 24.0 + GAP);
    let (x, _) = position_under(tray(-20.0, -1080.0), WIN, ext);
    assert_eq!(x, -WIDTH - EDGE);

    // window taller than the screen: stays under the icon, never above the screen top
    let short = screen(0.0, 0.0, 1024.0, 200.0);
    let (_, y) = position_under(tray(500.0, 0.0), Size { w: WIDTH, h: 900.0 }, short);
    assert_eq!(y, 24.0 + GAP);

    // screen narrower than the window: align to the left edge
    let narrow = screen(100.0, 0.0, 300.0, 800.0);
    let (x, _) = position_under(tray(250.0, 0.0), WIN, narrow);
    assert_eq!(x, 100.0);
}

#[test]
fn resize_height_is_clamped() {
    assert_eq!(clamp_height(50.0, 1000.0), MIN_HEIGHT);
    assert_eq!(clamp_height(420.0, 1000.0), 420.0);
    assert_eq!(clamp_height(5000.0, 1440.0), MAX_HEIGHT);
    // small screen: below MAX_HEIGHT, minus the margin
    let h = clamp_height(5000.0, 600.0);
    assert!((MIN_HEIGHT..600.0).contains(&h), "{h}");
    // tiny screen (min > available) and garbage never panic
    assert_eq!(clamp_height(400.0, 100.0), MIN_HEIGHT);
    assert_eq!(clamp_height(f64::NAN, 1000.0), MIN_HEIGHT);
    assert_eq!(clamp_height(f64::INFINITY, 1000.0), MAX_HEIGHT);
    assert_eq!(clamp_height(300.6, 1000.0), 301.0);
}

// [RF 4] Picking the tray's display with mixed DPI. Frames are in points; the tray rect is in
// physical pixels of its own display.
const MAIN_2X: (Rect, f64) = (
    Rect {
        x: 0.0,
        y: 0.0,
        w: 1512.0,
        h: 982.0,
    },
    2.0,
);
const EXT_1X: (Rect, f64) = (
    Rect {
        x: 1512.0,
        y: 0.0,
        w: 1920.0,
        h: 1080.0,
    },
    1.0,
);
const LEFT_1X: (Rect, f64) = (
    Rect {
        x: -1920.0,
        y: -200.0,
        w: 1920.0,
        h: 1080.0,
    },
    1.0,
);

fn px(x: f64, y: f64) -> Rect {
    Rect {
        x,
        y,
        w: 30.0,
        h: 24.0,
    }
}

#[test]
fn locate_tray_uses_cursor_for_mixed_dpi() {
    // x=2000 px on the 1x external; divided by the main display's scale (2) it is x=1000,
    // inside the main frame too. Only the cursor can tell them apart.
    let mons = [MAIN_2X, EXT_1X];
    let (tray, screen) = locate_tray(px(2000.0, 0.0), &mons, Some((2010.0, 10.0)));
    assert_eq!(screen, EXT_1X.0);
    assert_eq!(tray, px(2000.0, 0.0));

    // same rect, cursor on the main display: converted with scale 2
    let (tray, screen) = locate_tray(px(2000.0, 0.0), &mons, Some((1005.0, 5.0)));
    assert_eq!(screen, MAIN_2X.0);
    assert_eq!(
        tray,
        Rect {
            x: 1000.0,
            y: 0.0,
            w: 15.0,
            h: 12.0
        }
    );
}

#[test]
fn locate_tray_without_cursor_uses_each_displays_own_scale() {
    let mons = [MAIN_2X, EXT_1X];
    // 3300 px: on main it would be 1650 pt (outside main); on the external it is inside
    let (tray, screen) = locate_tray(px(3300.0, 0.0), &mons, None);
    assert_eq!(screen, EXT_1X.0);
    assert_eq!(tray, px(3300.0, 0.0));
    // a cursor outside every display is ignored, same result
    assert_eq!(
        locate_tray(px(3300.0, 0.0), &mons, Some((-9999.0, -9999.0))).1,
        EXT_1X.0
    );
    // truly ambiguous without a cursor (both conversions land inside): first listed wins
    assert_eq!(locate_tray(px(2000.0, 0.0), &mons, None).1, MAIN_2X.0);
}

#[test]
fn locate_tray_handles_negative_origin_and_degenerate_input() {
    let mons = [MAIN_2X, LEFT_1X];
    let (tray, screen) = locate_tray(px(-1000.0, -200.0), &mons, None);
    assert_eq!(screen, LEFT_1X.0);
    assert_eq!(tray, px(-1000.0, -200.0));
    let (_, screen) = locate_tray(px(-1000.0, -200.0), &mons, Some((-990.0, -190.0)));
    assert_eq!(screen, LEFT_1X.0);

    // nothing matches: first display, rect converted with its scale
    let (tray, screen) = locate_tray(px(99_999.0, 0.0), &mons, None);
    assert_eq!(screen, MAIN_2X.0);
    assert_eq!(tray.x, 49_999.5);

    // no displays at all / NaN: documented fallback, no panic
    let (tray, screen) = locate_tray(px(100.0, 0.0), &[], None);
    assert_eq!(screen, FALLBACK_SCREEN);
    assert_eq!(tray, px(100.0, 0.0));
    let nan = Rect {
        x: f64::NAN,
        y: 0.0,
        w: 30.0,
        h: 24.0,
    };
    let (_, screen) = locate_tray(nan, &[(MAIN_2X.0, f64::NAN)], Some((f64::NAN, 0.0)));
    assert_eq!(screen, MAIN_2X.0);
}

#[test]
fn a_new_page_forgets_what_the_old_one_was_told() {
    // After a web content process crash the page reloads: onInit must be sent again (the page
    // asks with get_state), the surface re-synced, and the setup view is gone.
    use ac_bar::popover::PageState;
    let mut p = PageState {
        init_sent: true,
        solid_sent: Some(true),
        setup_open: true,
    };
    p.on_page_started();
    assert_eq!(p, PageState::default());
    assert!(!p.init_sent && p.solid_sent.is_none() && !p.setup_open);
    // A visible popover needs onShow again or its content stays invisible (entrance animation).
    assert!(PageState::show_after_load(true));
    assert!(!PageState::show_after_load(false));
}

#[test]
fn cached_push_waits_for_every_command_and_an_in_flight_snapshot() {
    use ac_bar::popover::CachedPush;
    // Midea (slow) then Tuya toggled: Tuya's Ok must not push while Midea is still in flight.
    let mut g = CachedPush::default();
    g.command_started();
    g.command_started();
    assert!(
        !g.command_finished(true, false),
        "another command is still in flight"
    );
    assert!(g.command_finished(true, false), "last one done: push once");
    assert!(!g.snapshot_landed(), "already pushed");
    // A failure alone changes nothing to push; after an earlier Ok it still pushes when idle.
    g.command_started();
    assert!(!g.command_finished(false, false));
    g.command_started();
    g.command_started();
    assert!(!g.command_finished(true, false));
    assert!(
        g.command_finished(false, false),
        "the Ok is due once the failed one is done"
    );
    // An in-flight snapshot defers the push until it lands.
    g.command_started();
    assert!(!g.command_finished(true, true));
    assert!(g.snapshot_landed());
    assert!(!g.snapshot_landed());
}
