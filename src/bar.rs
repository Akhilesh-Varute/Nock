//! The top bar: a thin full-width strip that the notch hangs from. Left: name of
//! the app you are in. Right: Wi-Fi, Bluetooth, volume, battery and the date/time.
//! In right-edge mode the very same drawing runs turned a quarter turn clockwise
//! into the strip down the right side of the screen, so the app name ends up at
//! the top and the tray cluster and clock at the bottom. Redrawn only on events
//! (foreground change, radio change, once a minute), never on a fast timer.

use windows::Win32::Foundation::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::app::*;
use crate::gfx::*;
use crate::sys;

pub const BAR_H: f32 = 30.0;

/// Colours for the dark and light variants. The notch itself stays black.
#[derive(Clone, Copy)]
pub(crate) struct Theme {
    pub bg: Color,
    pub line: Color,
    pub t1: Color,
    pub t2: Color,
    pub hover: Color,
}

pub(crate) fn theme(light: bool) -> Theme {
    if light {
        Theme {
            bg: Color(0.96, 0.96, 0.97, 0.66),
            line: Color(0.0, 0.0, 0.0, 0.14),
            t1: Color(0.07, 0.07, 0.08, 0.96),
            t2: Color(0.07, 0.07, 0.08, 0.50),
            hover: Color(0.0, 0.0, 0.0, 0.10),
        }
    } else {
        Theme {
            bg: Color(0.05, 0.05, 0.06, 0.62),
            line: Color(1.0, 1.0, 1.0, 0.10),
            t1: Color::white(0.96),
            t2: Color::white(0.55),
            hover: Color::white(0.16),
        }
    }
}
const WM_MOUSELEAVE: u32 = 0x02A3;

#[derive(Clone, Copy, PartialEq)]
pub enum BarAct {
    Wifi,
    Bluetooth,
    Volume,
    Brightness,
    Battery,
    Clock,
}

pub struct Bar {
    pub hwnd: HWND,
    gfx: Gfx,
    pub hits: Vec<(Rect, BarAct)>,
    /// left edge of the leftmost right-side item (stats included): buddy and scenes stay left of it
    pub left_x: f32,
    pub hot: Option<BarAct>,
    tracking: bool,
    pub app_name: String,
    pub battery: Option<(u8, bool)>,
    pub light: bool,
}

impl Bar {
    #[cfg(test)]
    pub fn snapshot(&self) -> (i32, i32, Vec<u8>) {
        self.gfx.snapshot()
    }

    /// `w_px` / `h_px` are the window size in physical pixels: the monitor width by
    /// BAR_H for the top bar, or that same bar turned on its side (BAR_H wide, the
    /// strip's height tall) for the right edge.
    pub fn new(hwnd: HWND, w_px: i32, h_px: i32, scale: f32) -> Option<Bar> {
        let gfx = Gfx::new(w_px.max(64), h_px.max(16) + 2, scale).ok()?;
        Some(Bar {
            hwnd,
            gfx,
            hits: Vec::new(),
            left_x: f32::MAX,
            hot: None,
            tracking: false,
            app_name: String::new(),
            battery: None,
            light: sys::light_theme(),
        })
    }
}

const DAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

impl App {
    pub fn is_bar(&self, h: HWND) -> bool {
        self.bar.as_ref().map(|b| b.hwnd == h).unwrap_or(false)
    }

    /// Fade the top bar window (0..1).
    pub fn set_bar_alpha(&self, a: f32) {
        if let Some(b) = &self.bar {
            b.gfx.set_alpha(b.hwnd, a);
        }
    }

    pub fn bar_visible(&self) -> bool {
        // the column *is* the taskbar in right mode, so it ignores the top bar switch
        (self.cfg.top_bar || self.vertical()) && !self.hidden
    }

    pub fn rebuild_bar(&mut self) {
        let Some(old) = self.bar.take() else { return };
        let (w, h) = self.bar_px();
        let mut nb = Bar::new(old.hwnd, w, h, self.scale);
        if let Some(nb) = nb.as_mut() {
            nb.app_name = old.app_name;
            nb.battery = old.battery;
            nb.light = old.light;
        }
        self.bar = nb;
    }

    /// Show/hide the bar window to match settings, then repaint it.
    pub fn sync_bar(&mut self) {
        let vis = self.bar_visible();
        if let Some(b) = &self.bar {
            unsafe {
                let _ = ShowWindow(b.hwnd, if vis { SW_SHOWNOACTIVATE } else { SW_HIDE });
            }
        }
        if vis {
            self.refresh_bar_data();
            self.render_bar();
            self.raise_windows();
        }
        self.sync_buddy();
    }

    /// Keep both windows topmost, the notch above the bar.
    pub fn raise_windows(&self) {
        unsafe {
            let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE;
            if let Some(b) = &self.bar {
                let _ = SetWindowPos(b.hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, flags);
            }
            if let Some(st) = &self.stage {
                if st.active {
                    let _ = SetWindowPos(st.hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, flags);
                }
            }
            if let Some(bd) = &self.buddy {
                if bd.shown && !self.scene_active() {
                    let _ = SetWindowPos(bd.hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, flags);
                }
            }
            if let Some(p) = &self.pop {
                if p.kind.is_some() {
                    let _ = SetWindowPos(p.hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, flags);
                }
            }
            let _ = SetWindowPos(self.hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, flags);
        }
    }

    /// Refresh the cheap-to-read values (called on events and once a minute).
    pub fn refresh_bar_data(&mut self) {
        self.read_volume();
        let _ = self.radio.tx.send(crate::radio::Req::Refresh);
        let batt = sys::battery();
        let light = sys::light_theme();
        let fg = sys::foreground_app_name(&[self.hwnd]);
        if let Some((pct, charging)) = batt {
            self.buddy_battery(pct, charging);
        }
        if let Some(b) = self.bar.as_mut() {
            b.battery = batt;
            b.light = light;
            if let Some(n) = fg {
                b.app_name = n;
            }
        }
    }

    /// Windows switched light/dark (or another system setting changed).
    pub fn on_theme_change(&mut self) {
        if !self.bar_visible() {
            return;
        }
        let light = sys::light_theme();
        let changed = self.bar.as_ref().map(|b| b.light != light).unwrap_or(false);
        if changed {
            if let Some(b) = self.bar.as_mut() {
                b.light = light;
            }
            self.render_bar();
        }
    }

    pub fn on_bar_foreground(&mut self) {
        if !self.bar_visible() {
            return;
        }
        let bh = self.bar.as_ref().map(|b| b.hwnd);
        let mut skip = vec![self.hwnd];
        skip.extend(bh);
        if let Some(n) = sys::foreground_app_name(&skip) {
            if let Some(b) = self.bar.as_mut() {
                if b.app_name == n {
                    return;
                }
                b.app_name = n;
            }
            self.render_bar();
        }
    }

    pub fn render_bar(&mut self) {
        if !self.bar_visible() {
            return;
        }
        let scale = self.scale;
        let turn = self.vertical();
        // the same bar, either across the top or turned a quarter turn down the
        // right edge: only the surface and the transform differ
        // `pw` / `ph` are the window (and so the drawing surface): BAR_H wide and the
        // strip's height tall when turned, the monitor wide and BAR_H tall otherwise.
        // `w` is the bar's own length in points, which the drawing code lays out along.
        let (pw, ph, ox, oy) = if turn {
            let st = self.strip();
            ((BAR_H * scale).round() as i32, st.h().max(1), st.l, st.t)
        } else {
            (self.mon.right - self.mon.left, (BAR_H * scale).round() as i32, self.mon.left, self.mon.top)
        };
        let w = if turn { ph as f32 / scale } else { pw as f32 / scale };
        let (wifi, bt) = (self.radios.wifi, self.radios.bluetooth);
        let (vol, muted, has_vol) = (self.volume, self.muted, self.has_volume);
        let clock24 = self.cfg.clock_24h;
        let clock_style = self.cfg.clock_style;
        let stats = self.stats;
        let accent = self.accent;
        let active = self.pop_kind();
        // connecting: the icon breathes while a Wi-Fi / Bluetooth attempt is running
        let wifi_busy = sys::WIFI.lock().map(|w| w.busy.is_some()).unwrap_or(false);
        let bt_busy = self.bt_busy.is_some();
        let pulse = 0.62 + 0.38 * (self.link_phase as f32 * 0.42).sin();
        let Some(bar) = self.bar.as_mut() else { return };
        let g = &bar.gfx;
        let f = &g.fonts;
        let is_hot = |a: BarAct| bar.hot == Some(a) || active == Some(a);
        if g.begin(pw, ph).is_err() {
            // a surface that cannot be bound draws nothing at all, so leave a note
            sys::log_visibility(&format!("bar: could not bind a {pw}x{ph} surface"));
            return;
        }
        if turn {
            g.rotate_about(BAR_H / 2.0, BAR_H / 2.0, crate::layout::TURN);
        }
        let mut hits: Vec<(Rect, BarAct)> = Vec::new();
        let th = theme(bar.light);
        g.fill_rrect(Rect::new(0.0, 0.0, w, BAR_H), 0.0, th.bg);
        g.fill_rrect(Rect::new(0.0, BAR_H - 1.0, w, 1.0), 0.0, th.line);

        // left: app name (kept clear of the notch in the middle)
        let name_w = (w / 2.0 - 170.0).max(40.0);
        g.text(
            &bar.app_name,
            Rect::new(14.0, 0.0, name_w, BAR_H),
            &f.menu,
            th.t1,
            Align::Left,
        );

        // right: laid out right-to-left
        let (_, mo, day, wd, hh, mm, _, _) = sys::local_time();
        let time = if clock24 {
            format!("{:02}:{:02}", hh, mm)
        } else {
            let h12 = match hh % 12 {
                0 => 12,
                n => n,
            };
            format!("{}:{:02} {}", h12, mm, if hh < 12 { "AM" } else { "PM" })
        };
        let clock = format!(
            "{} {} {}  {}",
            DAYS[(wd % 7) as usize],
            day,
            MONTHS[((mo.max(1) - 1) % 12) as usize],
            time
        );
        let mut x = w - 10.0;
        let item_y = 4.0;
        let item_h = BAR_H - 8.0;
        let mut item = |width: f32| {
            x -= width;
            Rect::new(x, item_y, width, item_h)
        };

        let r = item(if clock24 { 128.0 } else { 148.0 });
        draw_hover(g, th.hover, r, is_hot(BarAct::Clock));
        match clock_style {
            1 | 2 => {
                // date on the left, an analog or binary clock on the right
                let date = format!("{} {} {}", DAYS[(wd % 7) as usize], day, MONTHS[((mo.max(1) - 1) % 12) as usize]);
                g.text(&date, Rect::new(r.x, r.y, r.w - 34.0, r.h), &f.small, th.t1, Align::Right);
                let (cx, cy) = (r.x + r.w - 15.0, r.y + r.h / 2.0);
                if clock_style == 1 {
                    g.fill_circle(cx, cy, 10.0, th.t1.fade(0.14));
                    g.fill_circle(cx, cy, 9.0, th.bg);
                    let a_h = ((hh % 12) as f32 + mm as f32 / 60.0) * std::f32::consts::TAU / 12.0;
                    let a_m = mm as f32 * std::f32::consts::TAU / 60.0;
                    g.line((cx, cy), (cx + a_h.sin() * 5.0, cy - a_h.cos() * 5.0), 1.8, th.t1);
                    g.line((cx, cy), (cx + a_m.sin() * 7.5, cy - a_m.cos() * 7.5), 1.2, accent);
                    g.fill_circle(cx, cy, 1.2, th.t1);
                } else {
                    // binary-coded decimal: columns are tens/ones of hours and minutes
                    let digits = [hh / 10, hh % 10, mm / 10, mm % 10];
                    for (c, d) in digits.iter().enumerate() {
                        for bit in 0..4u32 {
                            let on = (d >> (3 - bit)) & 1 == 1;
                            let col = if on { accent } else { th.t1.fade(0.16) };
                            g.fill_circle(cx - 9.0 + c as f32 * 6.0, cy - 7.5 + bit as f32 * 5.0, 1.9, col);
                        }
                    }
                }
            }
            3 => {
                // hours until Friday 00:00
                let days = (5 + 7 - wd % 7) % 7;
                let text = if wd % 7 == 5 {
                    "It's Friday!".to_string()
                } else {
                    let left = days * 1440 - (hh * 60 + mm);
                    format!("{}d {}h to Friday", left / 1440, (left % 1440) / 60)
                };
                g.text(&text, r, &f.small, th.t1, Align::Center);
            }
            _ => g.text(&clock, r, &f.small, th.t1, Align::Center),
        }
        hits.push((r, BarAct::Clock));

        if let Some((pct, charging)) = bar.battery {
            let r = item(66.0);
            draw_hover(g, th.hover, r, is_hot(BarAct::Battery));
            let col = if charging {
                Color(0.45, 0.85, 0.5, 1.0)
            } else if pct <= 20 {
                Color(1.0, 0.45, 0.4, 1.0)
            } else {
                th.t1
            };
            g.icon('\u{E83F}', Rect::new(r.x + 4.0, r.y, 20.0, r.h), &f.icon14, col);
            g.text(
                &format!("{}%", pct),
                Rect::new(r.x + 24.0, r.y, 40.0, r.h),
                &f.small,
                th.t1,
                Align::Left,
            );
            hits.push((r, BarAct::Battery));
        }

        if has_vol {
            let r = item(30.0);
            draw_hover(g, th.hover, r, is_hot(BarAct::Volume));
            let glyph = if muted || vol <= 0.001 { '\u{E74F}' } else { '\u{E767}' };
            g.icon(glyph, r, &f.icon14, th.t1);
            hits.push((r, BarAct::Volume));
        }

        {
            // always shown: the slider works even if Windows would not tell us the
            // current level (we can still set it)
            let r = item(30.0);
            draw_hover(g, th.hover, r, is_hot(BarAct::Brightness));
            g.icon('\u{E706}', r, &f.icon14, th.t1);
            hits.push((r, BarAct::Brightness));
        }

        for (state, glyph, act) in [
            (bt, '\u{E702}', BarAct::Bluetooth),
            (wifi, '\u{E701}', BarAct::Wifi),
        ] {
            if state.is_none() {
                continue;
            }
            let r = item(30.0);
            draw_hover(g, th.hover, r, is_hot(act));
            let mut col = if state == Some(true) { accent } else { th.t2 };
            let busy = match act {
                BarAct::Wifi => wifi_busy,
                _ => bt_busy,
            };
            if busy {
                col = Color(accent.0, accent.1, accent.2, pulse);
            }
            g.icon(glyph, r, &f.icon14, col);
            hits.push((r, act));
        }

        if let Some((cpu, mem)) = stats {
            // read-out only: not clickable, so it is not in `hits`
            let r = item(118.0);
            g.text(&format!("CPU {cpu}%  RAM {mem}%"), r, &f.small, th.t2, Align::Center);
        }
        bar.left_x = x;

        if turn {
            g.reset_transform();
        }
        let _ = g.end();
        bar.hits = hits;
        let _ = g.present(bar.hwnd, ox, oy, pw, ph);
    }

    // ------------------------------------------------------------- input --

    pub fn bar_msg(&mut self, hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        let lo = (lp.0 & 0xffff) as i16 as i32;
        let hi = ((lp.0 >> 16) & 0xffff) as i16 as i32;
        match msg {
            WM_MOUSEMOVE => {
                let (px, py) = self.bar_pt(lo, hi);
                let mut hot = None;
                if let Some(b) = self.bar.as_mut() {
                    hot = b.hits.iter().find(|(r, _)| r.contains(px, py)).map(|h| h.1);
                    if !b.tracking {
                        let mut t = TRACKMOUSEEVENT {
                            cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                            dwFlags: TME_LEAVE,
                            hwndTrack: hwnd,
                            dwHoverTime: 0,
                        };
                        unsafe {
                            if TrackMouseEvent(&mut t).is_ok() {
                                b.tracking = true;
                            }
                        }
                    }
                }
                self.set_bar_hot(hot);
                self.buddy_pointer(px);
                LRESULT(0)
            }
            m if m == WM_MOUSELEAVE => {
                if let Some(b) = self.bar.as_mut() {
                    b.tracking = false;
                }
                self.set_bar_hot(None);
                LRESULT(0)
            }
            WM_LBUTTONUP => {
                let (px, py) = self.bar_pt(lo, hi);
                if self.buddy_click(px, py) {
                    return LRESULT(0);
                }
                let hit = self
                    .bar
                    .as_ref()
                    .and_then(|b| b.hits.iter().find(|(r, _)| r.contains(px, py)).copied());
                if let Some((_, act)) = hit {
                    // the anchor is a screen point now: the icon's centre on whichever edge is live
                    if let Some(anchor) = self.bar_anchor(act) {
                        self.bar_click(act, anchor);
                    }
                }
                LRESULT(0)
            }
            WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
            _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
        }
    }

    fn set_bar_hot(&mut self, hot: Option<BarAct>) {
        let changed = match self.bar.as_mut() {
            Some(b) if b.hot != hot => {
                b.hot = hot;
                true
            }
            _ => false,
        };
        if changed {
            self.render_bar();
            self.bar_hover_changed(hot);
        }
    }

    /// A client point of the bar window, in the bar-space coordinates the drawing
    /// code uses (the inverse of the quarter turn in right mode).
    pub fn bar_pt(&self, px: i32, py: i32) -> (f32, f32) {
        let (x, y) = (px as f32 / self.scale, py as f32 / self.scale);
        if self.vertical() {
            crate::layout::unrotate(x, y, BAR_H)
        } else {
            (x, y)
        }
    }

    /// Screen point at the centre of a bar item (for placing a dropdown or tooltip).
    pub fn bar_anchor(&self, act: BarAct) -> Option<(i32, i32)> {
        let b = self.bar.as_ref()?;
        let r = b.hits.iter().find(|(_, a)| *a == act)?.0;
        let s = self.scale;
        if self.vertical() {
            // bar-space x runs down the strip, bar-space y runs in from its right edge
            let st = self.strip();
            Some((
                st.r - ((BAR_H - r.cy()) * s).round() as i32,
                st.t + (r.cx() * s).round() as i32,
            ))
        } else {
            Some((
                self.mon.left + (r.cx() * s).round() as i32,
                self.mon.top + ((BAR_H * 0.5) * s).round() as i32,
            ))
        }
    }

    fn bar_click(&mut self, act: BarAct, anchor: (i32, i32)) {
        self.open_pop(act, anchor);
    }
}

fn draw_hover(g: &Gfx, c: Color, r: Rect, on: bool) {
    if on {
        g.fill_rrect(r, 6.0, c);
    }
}
