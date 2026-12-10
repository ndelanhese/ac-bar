use ac_bar::popover::{clamp_height, position_under, Rect, Size, EDGE, GAP, MAX_HEIGHT, MIN_HEIGHT, WIDTH};

const WIN: Size = Size { w: WIDTH, h: 300.0 };

fn screen(x: f64, y: f64, w: f64, h: f64) -> Rect {
    Rect { x, y, w, h }
}

fn tray(x: f64, y: f64) -> Rect {
    Rect { x, y, w: 30.0, h: 24.0 }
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
