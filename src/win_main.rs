use std::sync::atomic::{AtomicPtr, Ordering};

use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::DataExchange::{
    AddClipboardFormatListener, RemoveClipboardFormatListener,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{CreateMutexW, GetCurrentProcess, TerminateProcess};
use windows::Win32::UI::Accessibility::*;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use app::App;

const WM_TRAY: u32 = WM_APP + 3;
const WM_MOUSELEAVE: u32 = 0x02A3;

static APP: AtomicPtr<App> = AtomicPtr::new(std::ptr::null_mut());

/// The app lives for the whole process and is only touched from the UI thread.
fn app() -> Option<&'static mut App> {
    unsafe { APP.load(Ordering::Relaxed).as_mut() }
}

fn lo(lp: LPARAM) -> i32 {
    (lp.0 & 0xffff) as i16 as i32
}
fn hi(lp: LPARAM) -> i32 {
    ((lp.0 >> 16) & 0xffff) as i16 as i32
}

fn main() -> Result<()> {
    // Release builds abort on panic, which would make the notch silently vanish.
    // Leave a note in %APPDATA%\\Notch\\crash.log so the cause can be found.
    std::panic::set_hook(Box::new(|info| {
        let _ = std::fs::write(store::data_dir().join("crash.log"), format!("{info}\n"));
    }));
    // Programs we launch inherit our working directory. Move it somewhere
    // harmless so Snipping Tool & co. never keep the project folder locked.
    let _ = std::env::set_current_dir(store::data_dir());
    unsafe {
        // one instance only
        let _single = CreateMutexW(None, true, w!("Local\\NockSingleInstance"))?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            return Ok(());
        }

        // 1 ms timer resolution: the default 15.6 ms makes every timer fire late and uneven
        windows::Win32::Media::timeBeginPeriod(1);
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        // OLE (not just COM): needed to accept dropped files and to drag them back out
        windows::Win32::System::Ole::OleInitialize(None)?;

        let hinst: HINSTANCE = GetModuleHandleW(None)?.into();
        let class = w!("NockWindow");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: hinst,
            lpszClassName: class,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            ..Default::default()
        };
        RegisterClassW(&wc);

        let hwnd = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
            class,
            w!(""), // no title: window pickers (OBS, screen recorders) skip untitled windows
            WS_POPUP,
            0,
            0,
            10,
            10,
            None,
            None,
            Some(hinst),
            None,
        )?;

        let boxed = Box::new(App::new(hwnd, sys::scale_of(sys::pick_monitor(store::load_config().monitor)))?);
        APP.store(Box::into_raw(boxed), Ordering::SeqCst);
        shelf::register(hwnd);

        // top bar window (same class; messages are routed by handle in wndproc)
        let bar_hwnd = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
            class,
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
        )?;
        let pop_hwnd = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
            class,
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
        )?;
        let buddy_hwnd = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
            class,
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
        )?;
        let stage_hwnd = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
            class,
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
        )?;
        if let Some(a) = app() {
            a.buddy = buddy::Buddy::new(buddy_hwnd, a.scale);
            a.stage = scene::Stage::new(stage_hwnd, a.scale);
            a.plan_scene();
            a.plan_peek();
            a.sync_stats();
            a.sync_water();
            a.sync_eyes();
            sys::sync_start_menu(a.cfg.start_menu);
            let mon_w = a.mon.right - a.mon.left;
            a.bar = bar::Bar::new(bar_hwnd, mon_w, a.scale);
            a.pop = pop::Pop::new(pop_hwnd, a.scale);
        }

        let _ = AddClipboardFormatListener(hwnd);
        // AltGr arrives as Ctrl+Alt, so layouts that type with AltGr+N/T/H can
        // pick Ctrl+Shift+Alt (hotkeys=2) or turn the shortcuts off (hotkeys=0)
        let mods = match app().map_or(1, |a| a.cfg.hotkeys) {
            0 => None,
            2 => Some(MOD_CONTROL | MOD_SHIFT | MOD_ALT | MOD_NOREPEAT),
            _ => Some(MOD_CONTROL | MOD_ALT | MOD_NOREPEAT),
        };
        if let Some(mods) = mods {
            // 1: pin, 3: quick-add a to-do from anywhere, 2: hide
            for (id, key) in [(1, 'N'), (3, 'T'), (2, 'H')] {
                let _ = RegisterHotKey(Some(hwnd), id, mods, key as u32);
            }
        }
        // Brightness hotkeys: Ctrl+Alt+PageUp/PageDown and Ctrl+Alt+Up/Down
        let _ = RegisterHotKey(Some(hwnd), 4, MOD_CONTROL | MOD_ALT, VK_PRIOR.0 as u32);
        let _ = RegisterHotKey(Some(hwnd), 5, MOD_CONTROL | MOD_ALT, VK_NEXT.0 as u32);
        let _ = RegisterHotKey(Some(hwnd), 6, MOD_CONTROL | MOD_ALT, VK_UP.0 as u32);
        let _ = RegisterHotKey(Some(hwnd), 7, MOD_CONTROL | MOD_ALT, VK_DOWN.0 as u32);
        let _ = SetWinEventHook(
            EVENT_SYSTEM_FOREGROUND,
            EVENT_SYSTEM_FOREGROUND,
            None,
            Some(win_event),
            0,
            0,
            WINEVENT_OUTOFCONTEXT,
        );
        add_tray(hwnd);

        if let Some(a) = app() {
            sys::watch_foreground_location(a.hwnd);
            a.on_foreground();
            a.update_reserve();
            a.sync_bar();
            a.load_brightness_once();
            a.on_media(); // pick up anything the media thread already found
            a.render();
            if !a.hidden {
                let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            }
            a.arm_minute_timer();
        }

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        #[allow(unreachable_code)]
        quit_now(hwnd)
    }
}

/// Remove everything we registered and terminate the process immediately.
/// Result of the background update check (see sys::check_update).
fn on_update(hwnd: HWND, code: usize) {
    let cur = env!("CARGO_PKG_VERSION");
    let latest = sys::LATEST.lock().unwrap().clone();
    let show = |text: &str, flags: MESSAGEBOX_STYLE| unsafe { MessageBoxW(Some(hwnd), &HSTRING::from(text), w!("Nock"), flags | MB_SETFOREGROUND) };
    match code {
        0 => {
            show("Couldn't check for updates. Are you online?", MB_OK | MB_ICONINFORMATION);
        }
        1 => {
            show(&format!("Nock {cur} is the latest version."), MB_OK | MB_ICONINFORMATION);
        }
        _ if sys::installed_by_setup() => {
            let q = format!("Nock {} is available (you have {cur}).\n\nUpdate now? Nock restarts by itself in a few seconds.", latest.trim_start_matches('v'));
            if show(&q, MB_YESNO | MB_ICONQUESTION) == IDYES {
                sys::install_update(&latest);
            }
        }
        _ => {
            let q = format!("Nock {} is available (you have {cur}).\n\nYes: update now (Nock downloads it and restarts).\nNo: open the download page instead.", latest.trim_start_matches('v'));
            match show(&q, MB_YESNOCANCEL | MB_ICONQUESTION) {
                IDYES => sys::update_portable(&latest),
                IDNO => sys::open_releases(),
                _ => {}
            }
        }
    }
}

fn quit_now(hwnd: HWND) -> ! {
    unsafe {
        remove_tray(hwnd);
        let _ = RemoveClipboardFormatListener(hwnd);
        let _ = UnregisterHotKey(Some(hwnd), 1);
        let _ = UnregisterHotKey(Some(hwnd), 2);
        let _ = TerminateProcess(GetCurrentProcess(), 0);
    }
    std::process::exit(0)
}

unsafe extern "system" fn win_event(
    _hook: HWINEVENTHOOK,
    _event: u32,
    _hwnd: HWND,
    _object: i32,
    _child: i32,
    _thread: u32,
    _time: u32,
) {
    if let Some(a) = app() {
        sys::watch_foreground_location(a.hwnd);
        a.on_foreground();
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let Some(a) = app() else {
        return DefWindowProcW(hwnd, msg, wp, lp);
    };
    if a.is_bar(hwnd) {
        return a.bar_msg(hwnd, msg, wp, lp);
    }
    if a.is_pop(hwnd) {
        return a.pop_msg(hwnd, msg, wp, lp);
    }
    if a.is_buddy(hwnd) || a.is_stage(hwnd) {
        return DefWindowProcW(hwnd, msg, wp, lp);
    }
    match msg {
        WM_TIMER => a.on_timer(wp.0),
        WM_MOUSEMOVE => a.on_mouse_move(lo(lp), hi(lp)),
        WM_MOUSELEAVE => a.on_mouse_leave(),
        WM_LBUTTONDOWN => a.on_lbutton_down(lo(lp), hi(lp)),
        WM_LBUTTONUP => a.on_lbutton_up(),
        WM_MOUSEWHEEL => {
            let delta = ((wp.0 >> 16) & 0xffff) as u16 as i16 as i32;
            let mut p = POINT {
                x: lo(lp),
                y: hi(lp),
            };
            let _ = ScreenToClient(hwnd, &mut p);
            a.on_wheel(delta, p.y);
        }
        WM_CHAR => a.on_char(wp.0 as u16),
        WM_KILLFOCUS => a.on_kill_focus(),
        WM_MOUSEACTIVATE => {
            let r = if a.is_entering() {
                MA_ACTIVATE
            } else {
                MA_NOACTIVATE
            };
            return LRESULT(r as isize);
        }
        WM_CLIPBOARDUPDATE => a.on_clipboard(),
        WM_SETTINGCHANGE => a.on_theme_change(),
        WM_HOTKEY => {
            match wp.0 {
                2 => a.toggle_tucked(),
                3 => a.quick_capture(),
                4 | 6 => a.adjust_brightness(a.cfg.bri_step as i32),
                5 | 7 => a.adjust_brightness(-(a.cfg.bri_step as i32)),
                _ => a.toggle_pinned_open(),
            }
        }
        WM_DPICHANGED => a.on_display_change((wp.0 & 0xffff) as f32 / 96.0),
        WM_DISPLAYCHANGE => {
            crate::filter::update_geometry();
            a.on_display_change(sys::scale_of(sys::pick_monitor(a.cfg.monitor)))
        }
        WM_TRAY => on_tray(hwnd, a, lp),
        WM_DESTROY => {
            sys::reserve_top(hwnd, &RECT::default(), 0);
            PostQuitMessage(0)
        }
        m if m == app::WM_FRAME => a.on_frame(),
        m if m == media::WM_MEDIA => a.on_media(),
        m if m == radio::WM_RADIO => a.on_radio(),
        m if m == radio::WM_BTDONE => a.on_bt_done(wp.0 != 0),
        m if m == sys::WM_POP => a.on_pop_data(),
        m if m == sys::WM_EDGE => a.on_edge(),
        m if m == sys::WM_FSCHK => a.on_fullscreen_check(),
        m if m == sys::WM_APPLIST => a.on_app_list(),
        m if m == sys::WM_UPDATE => on_update(hwnd, wp.0),
        m if m == sys::WM_MIC => a.update_call(),
        m if m == sys::WM_BRIGHT => a.on_brightness(wp.0 != 0, lp.0 as u32),
        _ => return DefWindowProcW(hwnd, msg, wp, lp),
    }
    LRESULT(0)
}

// --------------------------------------------------------------------- tray

/// The Notch icon, built from the PNG compiled into the exe (no resource compiler
/// needed). Falls back to the stock application icon if that ever fails.
fn app_icon() -> HICON {
    static PNG: &[u8] = include_bytes!("../assets/icon.png");
    unsafe {
        let size = GetSystemMetrics(SM_CXSMICON).max(16);
        CreateIconFromResourceEx(PNG, true, 0x0003_0000, size, size, LR_DEFAULTCOLOR)
            .or_else(|_| LoadIconW(None, IDI_APPLICATION))
            .unwrap_or_default()
    }
}

fn add_tray(hwnd: HWND) {
    unsafe {
        let mut nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: 1,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
            uCallbackMessage: WM_TRAY,
            hIcon: app_icon(),
            ..Default::default()
        };
        let tip: Vec<u16> = "Nock".encode_utf16().collect();
        nid.szTip[..tip.len()].copy_from_slice(&tip);
        let _ = Shell_NotifyIconW(NIM_ADD, &nid);
    }
}

fn remove_tray(hwnd: HWND) {
    unsafe {
        let nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: 1,
            ..Default::default()
        };
        let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
    }
}

fn on_tray(hwnd: HWND, a: &mut App, lp: LPARAM) {
    let ev = (lp.0 & 0xffff) as u32;
    if ev != WM_RBUTTONUP && ev != WM_CONTEXTMENU {
        if ev == WM_LBUTTONUP {
            a.toggle_pinned_open();
        }
        return;
    }
    unsafe {
        let Ok(menu) = CreatePopupMenu() else { return };
        let auto = if sys::autostart_enabled() {
            MF_CHECKED
        } else {
            MF_UNCHECKED
        };
        let _ = AppendMenuW(
            menu,
            MF_STRING,
            5,
            if a.tucked { w!("Show notch  (Ctrl+Alt+H)") } else { w!("Hide notch  (Ctrl+Alt+H)") },
        );
        let c24 = if a.cfg.clock_24h { MF_CHECKED } else { MF_UNCHECKED };
        let _ = AppendMenuW(menu, MF_STRING | c24, 11, w!("24-hour clock"));
        let tb = if a.cfg.top_bar { MF_CHECKED } else { MF_UNCHECKED };
        let _ = AppendMenuW(menu, MF_STRING | tb, 7, w!("Top bar"));
        let st = if a.cfg.stats { MF_CHECKED } else { MF_UNCHECKED };
        let fh = if a.cfg.fs_hide { MF_CHECKED } else { MF_UNCHECKED };
        let _ = AppendMenuW(menu, MF_STRING | fh, 16, w!("Hide in full-screen apps"));
        let ah = if a.cfg.auto_hide { MF_CHECKED } else { MF_UNCHECKED };
        let _ = AppendMenuW(menu, MF_STRING | ah, 50, w!("Auto-hide (show when pointer hits the top edge)"));
        let sh = if a.cfg.smart_hide { MF_CHECKED } else { MF_UNCHECKED };
        let _ = AppendMenuW(menu, MF_STRING | sh, 51, w!("Fade out when a window covers it"));
        let ac = if a.cfg.auto_close { MF_CHECKED } else { MF_UNCHECKED };
        let _ = AppendMenuW(menu, MF_STRING | ac, 17, w!("Close the panel when the pointer leaves"));
        let sm = if a.cfg.smart { MF_CHECKED } else { MF_UNCHECKED };
        let _ = AppendMenuW(menu, MF_STRING | sm, 18, w!("Smart hints (battery, break, copied link)"));
        let ss = if a.cfg.smart_sound { MF_CHECKED } else { MF_UNCHECKED };
        let _ = AppendMenuW(menu, MF_STRING | ss, 19, w!("Chime for meeting, battery and break hints"));
        let ab = if a.cfg.auto_break { MF_CHECKED } else { MF_UNCHECKED };
        let _ = AppendMenuW(menu, MF_STRING | ab, 13, w!("Auto break after focus (5 min)"));
        let _ = AppendMenuW(menu, MF_STRING | st, 10, w!("CPU and memory on the bar"));
        let res = if a.cfg.reserve_space { MF_CHECKED } else { MF_UNCHECKED };
        let _ = AppendMenuW(menu, MF_STRING | res, 6, w!("Reserve screen space (when top bar is off)"));
        if let Ok(sub) = CreatePopupMenu() {
            let cur = a.cfg.buddy;
            let mark = |id: u8| if cur == id { MF_CHECKED } else { MF_UNCHECKED };
            let _ = AppendMenuW(sub, MF_STRING | mark(0), 20, w!("Off"));
            let _ = AppendMenuW(sub, MF_STRING | mark(5), 25, w!("Robot (default)"));
            let _ = AppendMenuW(sub, MF_STRING | mark(2), 22, w!("Kitty"));
            let _ = AppendMenuW(sub, MF_SEPARATOR, 0, PCWSTR::null());
            let _ = AppendMenuW(sub, MF_STRING | mark(6), 26, w!("Ronin (pixel, talks)"));
            let _ = AppendMenuW(sub, MF_STRING | mark(7), 27, w!("Courier (pixel, talks)"));
            let _ = AppendMenuW(sub, MF_STRING | mark(8), 28, w!("Necromancer (pixel, talks)"));
            let _ = AppendMenuW(menu, MF_POPUP, sub.0 as usize, w!("Buddy"));
        }
        if let Ok(sub) = CreatePopupMenu() {
            let cur = a.cfg.idle_glance;
            let mark = |id: u8| if cur == id { MF_CHECKED } else { MF_UNCHECKED };
            let _ = AppendMenuW(sub, MF_STRING | mark(0), 90, w!("Off"));
            let _ = AppendMenuW(sub, MF_STRING | mark(1), 91, w!("Tasks left"));
            let _ = AppendMenuW(sub, MF_STRING | mark(2), 92, w!("Focus today"));
            let _ = AppendMenuW(sub, MF_STRING | mark(3), 93, w!("CPU and RAM"));
            let _ = AppendMenuW(sub, MF_STRING | mark(4), 94, w!("Next meeting"));
            let _ = AppendMenuW(menu, MF_POPUP, sub.0 as usize, w!("Idle glance"));
        }
        let fb = if a.cfg.idle_focus_bar { MF_CHECKED } else { MF_UNCHECKED };
        let _ = AppendMenuW(menu, MF_STRING | fb, 95, w!("Show focus progress on the notch"));
        let dl = if a.cfg.day_line { MF_CHECKED } else { MF_UNCHECKED };
        let _ = AppendMenuW(menu, MF_STRING | dl, 96, w!("Workday progress line on the notch"));
        let ic = if a.cfg.idle_cycle { MF_CHECKED } else { MF_UNCHECKED };
        let _ = AppendMenuW(menu, MF_STRING | ic, 97, w!("Scroll up over the notch cycles time, date, tasks"));
        let sd = if a.cfg.state_dot { MF_CHECKED } else { MF_UNCHECKED };
        let _ = AppendMenuW(menu, MF_STRING | sd, 98, w!("State dot on the notch (mic, battery, focus)"));
        let pk = if a.cfg.peek { MF_CHECKED } else { MF_UNCHECKED };
        let _ = AppendMenuW(menu, MF_STRING | pk, 99, w!("Buddy peeks over the notch now and then"));
        if let Ok(sub) = CreatePopupMenu() {
            let on = if a.cfg.scenes { MF_CHECKED } else { MF_UNCHECKED };
            let _ = AppendMenuW(sub, MF_STRING | on, 30, w!("Play scenes now and then"));
            let _ = AppendMenuW(sub, MF_SEPARATOR, 0, PCWSTR::null());
            let _ = AppendMenuW(sub, MF_STRING, 31, w!("Play: Showdown"));
            let _ = AppendMenuW(sub, MF_STRING, 32, w!("Play: Heist"));
            let _ = AppendMenuW(sub, MF_STRING, 33, w!("Play: Team-up"));
            let _ = AppendMenuW(sub, MF_STRING, 34, w!("Play: Duel at dusk"));
            let _ = AppendMenuW(sub, MF_STRING, 35, w!("Play: Rise"));
            let _ = AppendMenuW(sub, MF_STRING, 36, w!("Play: Alley fight"));
            let _ = AppendMenuW(sub, MF_STRING, 38, w!("Play: Harry vs Voldemort"));
            let _ = AppendMenuW(sub, MF_STRING, 39, w!("Play: Owl post"));
            let _ = AppendMenuW(sub, MF_STRING, 40, w!("Play: Harry and friends vs Voldemort"));
            let _ = AppendMenuW(sub, MF_STRING, 41, w!("Play: Quidditch"));
            let _ = AppendMenuW(sub, MF_STRING, 42, w!("Play: Dementor"));
            let _ = AppendMenuW(sub, MF_STRING, 43, w!("Play: Friday deploy"));
            let _ = AppendMenuW(sub, MF_STRING, 44, w!("Play: You're on mute"));
            let _ = AppendMenuW(sub, MF_STRING, 45, w!("Play: Low battery"));
            let _ = AppendMenuW(sub, MF_STRING, 37, w!("Play: Cricket six")); // scene 6
            let _ = AppendMenuW(menu, MF_POPUP, sub.0 as usize, w!("Scenes"));
        }
        if let Ok(sub) = CreatePopupMenu() {
            let cur = a.cfg.clock_style;
            for (i, name) in [w!("Digital"), w!("Analog"), w!("Binary"), w!("Hours until Friday")].into_iter().enumerate() {
                let m = if cur as usize == i { MF_CHECKED } else { MF_UNCHECKED };
                let _ = AppendMenuW(sub, MF_STRING | m, 60 + i, name);
            }
            let _ = AppendMenuW(menu, MF_POPUP, sub.0 as usize, w!("Clock style"));
        }
        if let Ok(sub) = CreatePopupMenu() {
            let cur = a.cfg.water_min;
            for (i, (mins, name)) in [(0u16, w!("Off")), (30, w!("Every 30 minutes")), (45, w!("Every 45 minutes")), (60, w!("Every hour")), (90, w!("Every 90 minutes"))].into_iter().enumerate() {
                let m = if cur == mins { MF_CHECKED } else { MF_UNCHECKED };
                let _ = AppendMenuW(sub, MF_STRING | m, 70 + i, name);
            }
            let _ = AppendMenuW(menu, MF_POPUP, sub.0 as usize, w!("Water reminder"));
        }
        if let Ok(sub) = CreatePopupMenu() {
            let cur = a.cfg.eye_min;
            for (i, (mins, name)) in [(0u16, w!("Off")), (20, w!("Every 20 minutes")), (30, w!("Every 30 minutes")), (45, w!("Every 45 minutes"))].into_iter().enumerate() {
                let m = if cur == mins { MF_CHECKED } else { MF_UNCHECKED };
                let _ = AppendMenuW(sub, MF_STRING | m, 80 + i, name);
            }
            let _ = AppendMenuW(menu, MF_POPUP, sub.0 as usize, w!("Look-away reminder (eyes)"));
        }
        let mons = sys::monitors().len();
        if mons > 1 {
            if let Ok(sub) = CreatePopupMenu() {
                let cur = a.cfg.monitor as usize;
                let _ = AppendMenuW(sub, MF_STRING | if cur == 0 { MF_CHECKED } else { MF_UNCHECKED }, 100, w!("Primary display"));
                for i in 1..=mons.min(16) {
                    let m = if cur == i { MF_CHECKED } else { MF_UNCHECKED };
                    let _ = AppendMenuW(sub, MF_STRING | m, 100 + i, &HSTRING::from(format!("Display {i}")));
                }
                let _ = AppendMenuW(menu, MF_POPUP, sub.0 as usize, w!("Show on display"));
            }
        }
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        if let Ok(bsub) = CreatePopupMenu() {
            let _ = AppendMenuW(bsub, MF_STRING, 178, w!("Detect monitors"));
            let _ = AppendMenuW(bsub, MF_STRING, 160, w!("Turn off display(s)"));
            let _ = AppendMenuW(bsub, MF_SEPARATOR, 0, PCWSTR::null());
            let ls = if a.cfg.link_sliders { MF_CHECKED } else { MF_UNCHECKED };
            let _ = AppendMenuW(bsub, MF_STRING | ls, 179, w!("Link sliders together"));
            let lc = if a.cfg.link_contrast { MF_CHECKED } else { MF_UNCHECKED };
            let _ = AppendMenuW(bsub, MF_STRING | lc, 180, w!("Link brightness & contrast"));
            let _ = AppendMenuW(bsub, MF_SEPARATOR, 0, PCWSTR::null());
            if let Ok(sub) = CreatePopupMenu() {
                let cur = a.cfg.oled_idle_min;
                for (i, (mins, name)) in [(0u8, w!("Off")), (2, w!("After 2 minutes")), (5, w!("After 5 minutes")), (10, w!("After 10 minutes")), (15, w!("After 15 minutes"))].into_iter().enumerate() {
                    let m = if cur == mins { MF_CHECKED } else { MF_UNCHECKED };
                    let _ = AppendMenuW(sub, MF_STRING | m, 161 + i, name);
                }
                let _ = AppendMenuW(bsub, MF_POPUP, sub.0 as usize, w!("OLED auto-dimming"));
            }
            if let Ok(sub) = CreatePopupMenu() {
                let cur = a.cfg.reapply_min;
                for (i, (mins, name)) in [(0u8, w!("Off")), (1, w!("Every 1 minute")), (5, w!("Every 5 minutes")), (15, w!("Every 15 minutes")), (30, w!("Every 30 minutes")), (60, w!("Every hour"))].into_iter().enumerate() {
                    let m = if cur == mins { MF_CHECKED } else { MF_UNCHECKED };
                    let _ = AppendMenuW(sub, MF_STRING | m, 181 + i, name);
                }
                let _ = AppendMenuW(bsub, MF_POPUP, sub.0 as usize, w!("Reapply brightness"));
            }
            if let Ok(sub) = CreatePopupMenu() {
                let cur = a.cfg.bri_step;
                for (i, (step, name)) in [(1u8, w!("1%")), (2, w!("2%")), (5, w!("5% (default)")), (10, w!("10%")), (15, w!("15%")), (20, w!("20%"))].into_iter().enumerate() {
                    let m = if cur == step { MF_CHECKED } else { MF_UNCHECKED };
                    let _ = AppendMenuW(sub, MF_STRING | m, 170 + i, name);
                }
                let _ = AppendMenuW(bsub, MF_POPUP, sub.0 as usize, w!("Brightness hotkey step"));
            }
            let _ = AppendMenuW(bsub, MF_SEPARATOR, 0, PCWSTR::null());
            let amb = if a.cfg.filter_amber { MF_CHECKED } else { MF_UNCHECKED };
            let _ = AppendMenuW(bsub, MF_STRING | amb, 176, w!("Warm amber night dimmer tint"));
            let rem = if a.cfg.remember_bri { MF_CHECKED } else { MF_UNCHECKED };
            let _ = AppendMenuW(bsub, MF_STRING | rem, 177, w!("Remember last brightness"));
            let _ = AppendMenuW(menu, MF_POPUP, bsub.0 as usize, w!("Brightness & displays"));
        }
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(menu, MF_STRING | auto, 1, w!("Start with Windows"));
        let sm = if a.cfg.start_menu { MF_CHECKED } else { MF_UNCHECKED };
        let _ = AppendMenuW(menu, MF_STRING | sm, 14, w!("Show in Start menu and search"));
        let _ = AppendMenuW(menu, MF_STRING, 2, w!("Edit pinned apps"));
        let _ = AppendMenuW(menu, MF_STRING, 3, w!("Reload pinned apps"));
        let _ = AppendMenuW(menu, MF_STRING, 4, w!("Open settings folder"));
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(menu, MF_STRING, 15, w!("Check for updates"));
        let _ = AppendMenuW(menu, MF_STRING, 9, w!("Quit"));

        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let _ = SetForegroundWindow(hwnd);
        let cmd = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON,
            pt.x,
            pt.y,
            None,
            hwnd,
            None,
        );
        let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(menu);

        match cmd.0 {
            1 => sys::set_autostart(!sys::autostart_enabled()),
            2 => sys::open(
                "notepad.exe",
                &format!("\"{}\"", store::apps_path().display()),
            ),
            3 => a.reload_apps(),
            5 => a.toggle_tucked(),
            6 => a.toggle_reserve(),
            7 => a.toggle_top_bar(),
            10 => a.toggle_stats(),
            11 => a.toggle_clock24(),
            13 => a.toggle_auto_break(),
            16 => a.toggle_fs_hide(),
            17 => a.toggle_auto_close(),
            50 => a.toggle_auto_hide(),
            51 => a.toggle_smart_hide(),
            18 => a.toggle_smart(),
            19 => a.toggle_smart_sound(),
            14 => {
                a.cfg.start_menu = !a.cfg.start_menu;
                store::save_config(&a.cfg);
                sys::sync_start_menu(a.cfg.start_menu);
            }
            4 => sys::open(&store::data_dir().to_string_lossy(), ""),
            15 if sys::is_packaged() => {
                // Store policy: a Store app is updated only by the Store
                MessageBoxW(Some(hwnd), w!("Nock updates itself through the Microsoft Store."), w!("Nock"), MB_OK | MB_ICONINFORMATION | MB_SETFOREGROUND);
            }
            15 => sys::check_update(hwnd.0 as isize),
            20..=29 => a.set_buddy((cmd.0 - 20) as u8),
            90..=94 => a.set_idle_glance((cmd.0 - 90) as u8),
            95 => a.toggle_idle_focus_bar(),
            96 => a.toggle_day_line(),
            97 => a.toggle_idle_cycle(),
            98 => a.toggle_state_dot(),
            99 => a.toggle_peek(),
            30 => a.toggle_scenes(),
            60..=63 => a.set_clock_style((cmd.0 - 60) as u8),
            80..=83 => a.set_eye_min([0u16, 20, 30, 45][(cmd.0 - 80) as usize]),
            70..=74 => a.set_water_min([0u16, 30, 45, 60, 90][(cmd.0 - 70) as usize]),
            100..=116 => a.set_monitor((cmd.0 - 100) as u8),
            31..=45 => a.play_scene((cmd.0 - 31) as usize),
            160 => sys::turn_off_screens(),
            161..=165 => a.set_oled_idle_min([0u8, 2, 5, 10, 15][(cmd.0 - 161) as usize]),
            170..=175 => a.set_bri_step([1u8, 2, 5, 10, 15, 20][(cmd.0 - 170) as usize]),
            176 => a.toggle_filter_amber(),
            177 => a.toggle_remember_bri(),
            178 => a.detect_monitors(),
            179 => a.toggle_link_sliders(),
            180 => a.toggle_link_contrast(),
            181..=186 => a.set_reapply_min([0u8, 1, 5, 15, 30, 60][(cmd.0 - 181) as usize]),
            9 => {
                // Clean up, then end the process outright so no helper thread,
                // hook or COM apartment can keep notch.exe alive.
                let _ = DestroyWindow(hwnd);
                quit_now(hwnd);
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_messages_are_all_different() {
        let all = [
            ("media", media::WM_MEDIA),
            ("brightness", sys::WM_BRIGHT),
            ("tray", WM_TRAY),
            ("radio", radio::WM_RADIO),
            ("popup", sys::WM_POP),
            ("edge", sys::WM_EDGE),
            ("fullscreen", sys::WM_FSCHK),
            ("bluetooth done", radio::WM_BTDONE),
            ("app list", sys::WM_APPLIST),
            ("update", sys::WM_UPDATE),
            ("mic", sys::WM_MIC),
            ("frame", app::WM_FRAME),
        ];
        for (i, (na, a)) in all.iter().enumerate() {
            for (nb, b) in &all[i + 1..] {
                assert_ne!(a, b, "{na} and {nb} use the same message number");
            }
        }
    }
}
