//! The top bar: a thin full-width strip that the notch
//! hangs from. Left: name of the app you are in. Right: Wi-Fi, Bluetooth,
//! volume, battery and the date/time. Redrawn only on events (foreground change,
//! radio change, once a minute), never on a fast timer.

use std::time::Instant;

use windows::core::w;
use windows::Win32::Foundation::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::app::*;
use crate::gfx::*;
use crate::sys;

pub const BAR_H: f32 = 30.0;
const SLEIGH_MAX_W: f32 = 520.0;

struct WinterSleigh {
    hwnd: HWND,
    gfx: Gfx,
    started: Instant,
    next_cameo: Instant,
    active: bool,
    shown: bool,
}

impl WinterSleigh {
    fn new(scale: f32) -> Option<WinterSleigh> {
        unsafe {
            let hinst: HINSTANCE = GetModuleHandleW(None).ok()?.into();
            let hwnd = CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
                w!("NockWindow"),
                w!(""),
                WS_POPUP,
                0,
                0,
                10,
                10,
                None,
                None,
                Some(hinst),
                None,
            )
            .ok()?;
            let gfx = Gfx::new(
                ((SLEIGH_MAX_W + 2.0) * scale).ceil() as i32,
                ((BAR_H + 2.0) * scale).ceil() as i32,
                scale,
            )
            .ok()?;
            let now = Instant::now();
            Some(WinterSleigh {
                hwnd,
                gfx,
                started: now,
                next_cameo: now, // play one cameo shortly after launch during Dec 20-27
                active: true,
                shown: false,
            })
        }
    }
}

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
    sleigh: Option<WinterSleigh>,
}

impl Bar {
    #[cfg(test)]
    pub fn snapshot(&self) -> (i32, i32, Vec<u8>) {
        self.gfx.snapshot()
    }

    pub fn new(hwnd: HWND, mon_w_px: i32, scale: f32) -> Option<Bar> {
        let gfx = Gfx::new(mon_w_px.max(200), (BAR_H * scale).ceil() as i32 + 2, scale).ok()?;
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
            sleigh: None,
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
        self.cfg.top_bar && !self.hidden
    }

    pub fn rebuild_bar(&mut self) {
        let Some(old) = self.bar.take() else { return };
        let w = self.mon.right - self.mon.left;
        let mut nb = Bar::new(old.hwnd, w, self.scale);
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
        } else if let Some(b) = self.bar.as_mut() {
            if let Some(s) = b.sleigh.as_mut() {
                if s.shown {
                    s.shown = false;
                    unsafe {
                        let _ = ShowWindow(s.hwnd, SW_HIDE);
                    }
                }
            }
        }
        self.sync_buddy();
    }

    /// Keep both windows topmost, the notch above the bar.
    pub fn raise_windows(&self) {
        unsafe {
            let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE;
            if let Some(b) = &self.bar {
                let _ = SetWindowPos(b.hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, flags);
                if let Some(s) = &b.sleigh {
                    if s.shown && !self.scene_active() {
                        let _ = SetWindowPos(s.hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, flags);
                    }
                }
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
        let mon_w = self.mon.right - self.mon.left;
        let (pw, ph) = (mon_w, (BAR_H * scale).round() as i32);
        let w = pw as f32 / scale;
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
            return;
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

        let _ = g.end();
        bar.hits = hits;
        let _ = g.present(bar.hwnd, self.mon.left, self.mon.top, pw, ph);
    }

    /// Render the smooth 30 fps left-side winter Santa sleigh cameo (Dec 20-27)
    /// into its own tiny click-through layered window above the bar.
    /// Plays once per cameo (~8.5 s) every few minutes and hides whenever a stage scene runs.
    pub fn render_winter_sleigh(&mut self) {
        let vis = self.bar_visible() && crate::buddy::is_winter_week() && !self.scene_active();
        let scale = self.scale;
        let mon_left = self.mon.left;
        let mon_top = self.mon.top;
        let w = (self.mon.right - self.mon.left) as f32 / scale;
        let winter_tick = self.winter_tick;
        let Some(bar) = self.bar.as_mut() else { return };
        let app_est_w = (bar.app_name.chars().count() as f32 * 7.2 + 28.0).clamp(50.0, 220.0);
        let ls = app_est_w + 8.0;
        let le = (w / 2.0 - 178.0).min(ls + SLEIGH_MAX_W);
        let span = le - ls;

        if !vis || span <= 86.0 {
            if let Some(s) = bar.sleigh.as_mut() {
                if s.shown {
                    s.shown = false;
                    unsafe {
                        let _ = ShowWindow(s.hwnd, SW_HIDE);
                    }
                }
            }
            return;
        }

        if bar.sleigh.is_none() {
            bar.sleigh = WinterSleigh::new(scale);
        }
        let Some(s) = bar.sleigh.as_mut() else { return };
        let now = Instant::now();
        if !s.active {
            if now >= s.next_cameo {
                s.active = true;
                s.started = now;
            } else {
                if s.shown {
                    s.shown = false;
                    unsafe {
                        let _ = ShowWindow(s.hwnd, SW_HIDE);
                    }
                }
                return;
            }
        }

        let t = s.started.elapsed().as_secs_f32();
        const CAMEO_SECS: f32 = 8.5;
        if t >= CAMEO_SECS {
            s.active = false;
            // Wait 4-6 minutes before the next holiday cameo
            let delay_s = 240 + (winter_tick as u64 % 120);
            s.next_cameo = now + std::time::Duration::from_secs(delay_s);
            if s.shown {
                s.shown = false;
                unsafe {
                    let _ = ShowWindow(s.hwnd, SW_HIDE);
                }
            }
            return;
        }

        let pw = (span * scale).round() as i32;
        let ph = (BAR_H * scale).round() as i32;
        if s.gfx.begin(pw, ph).is_err() {
            return;
        }

        // drifting bright snowflakes driven by smooth wall-clock seconds
        let fade = ((t / 0.8).min(1.0) * ((CAMEO_SECS - t) / 0.8).min(1.0)).clamp(0.0, 1.0);
        for i in 0..14u32 {
            let fi = i as f32;
            let fx = (fi * 23.7 + (t * 1.4 + fi * 1.3).sin() * 4.5).rem_euclid(span);
            let speed = 9.0 + (i % 3) as f32 * 3.5;
            let fy = ((t * speed + fi * 6.3).rem_euclid(BAR_H - 4.0)) + 2.0;
            let r = if i % 4 == 0 { 1.4 } else { 0.9 };
            let a = if i % 2 == 0 { 0.92 } else { 0.65 } * fade;
            s.gfx.fill_circle(fx, fy, r, Color(1.0, 1.0, 1.0, a));
        }

        // single smooth left -> right cameo pass
        let norm = (t / CAMEO_SECS).clamp(0.0, 1.0);
        let dir = 1.0f32;
        let travel = (span - 44.0).max(1.0);
        let sx = 18.0 + norm * travel;
        let sy = 19.5 + (t * 3.2).sin() * 1.8;
        let snow = Color(1.0, 1.0, 1.0, fade);
        let red = Color(0.95, 0.20, 0.22, fade);
        let gold = Color(1.0, 0.84, 0.28, fade);
        let brown = Color(0.66, 0.42, 0.22, fade);

        s.gfx.line((sx - 10.0 * dir, sy + 5.5), (sx + 7.0 * dir, sy + 5.5), 1.4, gold);
        s.gfx.fill_rrect(Rect::new(sx - 8.5, sy - 0.5, 17.0, 5.2), 2.2, red);
        s.gfx.fill_circle(sx - 1.5 * dir, sy - 2.6, 2.3, snow);
        s.gfx.fill_poly(
            &[
                (sx - 4.0 * dir, sy - 4.2),
                (sx + 1.0 * dir, sy - 4.2),
                (sx - 3.0 * dir, sy - 8.2),
            ],
            red,
        );
        s.gfx.fill_circle(sx - 3.2 * dir, sy - 8.4, 1.25, snow);
        let rx = sx + 17.0 * dir;
        let ry = sy + 0.5 + (t * 3.2 + 1.0).sin() * 1.4;
        s.gfx.line((sx + 6.5 * dir, sy + 0.5), (rx - 2.5 * dir, ry), 0.9, gold);
        s.gfx.fill_rrect(Rect::new(rx - 4.0, ry - 1.8, 8.0, 4.0), 1.8, brown);
        s.gfx.fill_circle(rx + 4.2 * dir, ry - 2.4, 2.0, brown);
        s.gfx.line((rx + 3.5 * dir, ry - 4.2), (rx + 5.2 * dir, ry - 6.6), 0.95, brown);
        s.gfx.fill_circle(rx + 6.2 * dir, ry - 2.2, 1.25, Color(1.0, 0.28, 0.24, fade));
        s.gfx.fill_circle(sx - 13.0 * dir, sy + 2.5, 1.1, Color(1.0, 0.92, 0.65, 0.85 * fade));
        s.gfx.fill_circle(sx - 17.5 * dir, sy + 1.0, 0.8, Color(1.0, 1.0, 1.0, 0.70 * fade));

        let _ = s.gfx.end();
        let px = mon_left + (ls * scale).round() as i32;
        let _ = s.gfx.present(s.hwnd, px, mon_top, pw, ph);
        let needs_raise = !s.shown;
        s.shown = true;
        if needs_raise {
            unsafe {
                let _ = ShowWindow(s.hwnd, SW_SHOWNOACTIVATE);
                let _ = SetWindowPos(s.hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
            }
            self.raise_windows();
        }
    }

    // ------------------------------------------------------------- input --

    pub fn bar_msg(&mut self, hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        let lo = (lp.0 & 0xffff) as i16 as i32;
        let hi = ((lp.0 >> 16) & 0xffff) as i16 as i32;
        match msg {
            WM_MOUSEMOVE => {
                let s = self.scale;
                let (px, py) = (lo as f32 / s, hi as f32 / s);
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
                let s = self.scale;
                let (px, py) = (lo as f32 / s, hi as f32 / s);
                if self.buddy_click(px, py) {
                    return LRESULT(0);
                }
                let hit = self
                    .bar
                    .as_ref()
                    .and_then(|b| b.hits.iter().find(|(r, _)| r.contains(px, py)).copied());
                if let Some((r, act)) = hit {
                    let anchor = self.mon.left + (r.cx() * self.scale).round() as i32;
                    self.bar_click(act, anchor);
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

    /// Screen x of the centre of a bar item (for placing a dropdown or tooltip).
    pub fn bar_anchor(&self, act: BarAct) -> Option<i32> {
        let b = self.bar.as_ref()?;
        let r = b.hits.iter().find(|(_, a)| *a == act)?.0;
        Some(self.mon.left + (r.cx() * self.scale).round() as i32)
    }

    fn bar_click(&mut self, act: BarAct, anchor: i32) {
        self.open_pop(act, anchor);
    }
}

fn draw_hover(g: &Gfx, c: Color, r: Rect, on: bool) {
    if on {
        g.fill_rrect(r, 6.0, c);
    }
}
