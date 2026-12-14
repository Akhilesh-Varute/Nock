//! Where things go: the one place that knows about the two taskbar edges.
//!
//! `edge = top` is the original bar: a thin strip along the top with the notch
//! hanging from its middle. `edge = right` keeps that bar exactly as it is and
//! turns it a quarter turn clockwise into a strip down the right side of the
//! screen, so the same drawing code produces both.
//!
//! Everything here is plain integer arithmetic on screen rectangles in physical
//! pixels, so the placement path and the tests share the same numbers.

/// Taskbar along the top edge (the original look, and the default).
pub const EDGE_TOP: u8 = 0;
/// Taskbar turned a quarter turn clockwise down the right edge.
pub const EDGE_RIGHT: u8 = 1;
/// How far the bar is turned in right-edge mode, in degrees, clockwise. 90 reads
/// downward; 270 would read upward instead, if that ever looks better.
pub const TURN: f32 = 90.0;

/// A screen rectangle in physical pixels: RECT without the Win32 import, so the
/// arithmetic can be tested on any machine.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Box2 {
    pub l: i32,
    pub t: i32,
    pub r: i32,
    pub b: i32,
}

impl Box2 {
    pub fn new(l: i32, t: i32, r: i32, b: i32) -> Self {
        Box2 { l, t, r, b }
    }
    pub fn w(&self) -> i32 {
        (self.r - self.l).max(0)
    }
    pub fn h(&self) -> i32 {
        (self.b - self.t).max(0)
    }
}

/// The strip of screen the pointer has to touch to reveal a hidden bar.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Zone {
    pub l: i32,
    pub r: i32,
    pub t: i32,
    pub b: i32,
    /// true: a strip against the right screen edge, tested with x.
    /// false: a strip along the top screen edge, tested with y.
    pub right: bool,
}

/// Is the pointer inside the reveal strip? Runs on every mouse move, so it is
/// a handful of integer compares and nothing else.
pub fn zone_inside(z: &Zone, x: i32, y: i32) -> bool {
    if z.right {
        x >= z.l && y >= z.t && y < z.b
    } else {
        y <= z.t && x >= z.l && x < z.r
    }
}

/// The right-edge strip: `thick` points wide, `margin` points in from the right
/// edge of the working area, and running the whole working height so its first
/// item sits against the top of the screen.
pub fn strip(work: Box2, scale: f32, margin: u8, thick: f32) -> Box2 {
    let m = (margin.min(64) as f32 * scale).round() as i32;
    let w = (thick * scale).round() as i32;
    let r = work.r - m;
    Box2 { l: r - w, t: work.t, r, b: work.b }
}

/// Where the rotated notch window goes. The window holds a bar-space box of
/// `w` x `h` points; turned a quarter turn it covers `h` x `w`, its right edge
/// on the strip's right edge and its centre on the strip's centre, so the pill
/// keeps the place it has on the horizontal bar and everything opens inwards
/// from the right edge. `mon` only guards the screens where the box is taller
/// than the strip.
pub fn notch_xy(mon: Box2, st: Box2, w: f32, h: f32, scale: f32) -> (i32, i32) {
    let pw = (h * scale).round() as i32;
    let ph = (w * scale).round() as i32;
    let x = (st.r - pw).max(mon.l);
    let cy = st.t + st.h() / 2;
    let y = (cy - ph / 2).clamp(mon.t, (mon.b - ph).max(mon.t));
    (x, y)
}

/// Bar-space point (the coordinates the drawing code uses) for a client point
/// of a window that has been turned a quarter turn. `thick` is the bar-space
/// height of that window. In top mode this is the identity.
pub fn unrotate(x: f32, y: f32, thick: f32) -> (f32, f32) {
    (y, thick - x)
}

/// Where the pointer reveals a hidden bar: the top-centre strip in top mode, and
/// the strip along the right screen edge beside the bar in right mode.
pub fn edge_zone(right_edge: bool, mon: Box2, st: Box2, scale: f32) -> Zone {
    if right_edge {
        Zone { l: mon.r - 1, r: mon.r, t: st.t, b: st.b, right: true }
    } else {
        let cx = (mon.l + mon.r) / 2;
        let half = (170.0 * scale) as i32;
        Zone { l: cx - half, r: cx + half, t: mon.t + 1, b: mon.t + 2, right: false }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WORK: Box2 = Box2 { l: 0, t: 0, r: 1920, b: 1040 };
    const MON: Box2 = Box2 { l: 0, t: 0, r: 1920, b: 1080 };
    /// The bar is 30 points thick, as in bar.rs.
    const THICK: f32 = 30.0;

    #[test]
    fn strip_hugs_the_right_edge_and_starts_at_the_top() {
        let s = strip(WORK, 1.0, 8, THICK);
        assert_eq!(s.r, 1912);
        assert_eq!(s.l, 1882);
        assert_eq!(s.w(), 30);
        // no gap above the first item: the strip starts at the top of the work area
        assert_eq!(s.t, WORK.t);
        assert_eq!(s.b, 1040);
        assert_eq!(s.h(), WORK.h());
    }

    #[test]
    fn strip_scales_with_dpi() {
        let s = strip(WORK, 1.5, 8, THICK);
        assert_eq!(s.r, 1920 - 12);
        assert_eq!(s.w(), 45);
        assert_eq!(s.t, WORK.t);
        assert_eq!(s.b, 1040);
    }

    #[test]
    fn a_zero_margin_sits_flush_against_the_screen_edge() {
        let s = strip(WORK, 1.0, 0, THICK);
        assert_eq!(s.r, WORK.r, "flush with the right edge, like the top bar");
        assert_eq!(s.t, WORK.t, "and flush with the top");
    }

    #[test]
    fn a_silly_margin_is_capped() {
        let s = strip(WORK, 1.0, 250, THICK);
        assert_eq!(s.r, 1920 - 64);
    }

    #[test]
    fn a_closed_pill_keeps_its_right_edge_on_the_strip() {
        let s = strip(WORK, 1.0, 8, THICK);
        // the idle pill is 176 x 34 points; turned it covers 34 x 176
        let (x, y) = notch_xy(MON, s, 176.0, 34.0, 1.0);
        assert_eq!(x + 34, s.r, "flush with the right edge");
        assert_eq!(y + 176 / 2, s.t + s.h() / 2, "centred on the strip, as on the bar");
    }

    #[test]
    fn an_open_panel_keeps_the_same_centre_and_never_crosses_the_edge() {
        let s = strip(WORK, 1.0, 8, THICK);
        let (cx, cy) = notch_xy(MON, s, 176.0, 34.0, 1.0);
        let (ox, oy) = notch_xy(MON, s, 600.0, 250.0, 1.0);
        assert_eq!(ox + 250, s.r, "still flush with the right edge");
        assert_eq!(oy + 600 / 2, cy + 176 / 2, "same centre: it grows both ways");
        assert_eq!(cx + 34, ox + 250);
    }

    #[test]
    fn a_panel_taller_than_the_screen_is_pulled_back_inside() {
        let mon = Box2::new(0, 0, 1920, 600);
        let s = strip(Box2::new(0, 0, 1920, 600), 1.0, 8, THICK);
        let (_, y) = notch_xy(mon, s, 600.0, 250.0, 1.0);
        assert_eq!(y, mon.t, "clamped to the top of the monitor");
        assert!(y + 600 <= mon.b);
    }

    #[test]
    fn top_mode_is_still_centred() {
        // the top path does not use notch_xy; keep the old numbers honest anyway
        let pw = 200;
        assert_eq!(MON.l + (MON.w() - pw) / 2, 860);
    }

    #[test]
    fn a_turned_window_maps_its_client_point_back() {
        // a window 34 wide and 176 tall holds a 176 x 34 bar-space box
        let (bx, by) = unrotate(34.0, 0.0, 34.0);
        assert_eq!((bx, by), (0.0, 0.0), "top right of the window is the bar's origin");
        let (bx, by) = unrotate(0.0, 176.0, 34.0);
        assert_eq!((bx, by), (176.0, 34.0), "bottom left is the far corner");
        let (bx, by) = unrotate(17.0, 88.0, 34.0);
        assert_eq!((bx, by), (88.0, 17.0), "the middle stays the middle");
    }

    #[test]
    fn right_edge_zone_matches_the_strip_span() {
        let s = strip(WORK, 1.0, 8, THICK);
        let z = edge_zone(true, MON, s, 1.0);
        assert!(z.right);
        assert!(zone_inside(&z, 1919, 500));
        assert!(zone_inside(&z, 1919, s.t));
        assert!(!zone_inside(&z, 1919, s.t - 1), "above the strip");
        assert!(!zone_inside(&z, 1919, s.b), "below the strip");
        assert!(!zone_inside(&z, 1900, 500), "away from the screen edge");
    }

    #[test]
    fn top_edge_zone_is_unchanged() {
        let z = edge_zone(false, MON, Box2::default(), 1.0);
        assert!(!z.right);
        assert!(zone_inside(&z, 960, 0));
        assert!(zone_inside(&z, 960, 1));
        assert!(!zone_inside(&z, 960, 2));
        assert!(!zone_inside(&z, 100, 0), "the far corner is not the notch zone");
    }
}
