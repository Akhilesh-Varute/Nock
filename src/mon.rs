use std::sync::OnceLock;
use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryA};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct PhysicalMonitor {
    pub handle: HANDLE,
    pub desc: [u16; 128],
}

type FnGetNumberOfPhysicalMonitorsFromHMONITOR =
    unsafe extern "system" fn(HMONITOR, *mut u32) -> BOOL;
type FnGetPhysicalMonitorsFromHMONITOR =
    unsafe extern "system" fn(HMONITOR, u32, *mut PhysicalMonitor) -> BOOL;
type FnDestroyPhysicalMonitors =
    unsafe extern "system" fn(u32, *const PhysicalMonitor) -> BOOL;
type FnGetMonitorBrightness =
    unsafe extern "system" fn(HANDLE, *mut u32, *mut u32, *mut u32) -> BOOL;
type FnSetMonitorBrightness =
    unsafe extern "system" fn(HANDLE, u32) -> BOOL;
type FnGetVCPFeatureAndVCPFeatureReply =
    unsafe extern "system" fn(HANDLE, u8, *mut u32, *mut u32, *mut u32) -> BOOL;
type FnSetVCPFeature =
    unsafe extern "system" fn(HANDLE, u8, u32) -> BOOL;

pub struct Dxva2 {
    pub get_count: FnGetNumberOfPhysicalMonitorsFromHMONITOR,
    pub get_monitors: FnGetPhysicalMonitorsFromHMONITOR,
    pub destroy_monitors: FnDestroyPhysicalMonitors,
    pub get_brightness: FnGetMonitorBrightness,
    pub set_brightness: FnSetMonitorBrightness,
    pub get_vcp: Option<FnGetVCPFeatureAndVCPFeatureReply>,
    pub set_vcp: Option<FnSetVCPFeature>,
}

static DXVA2: OnceLock<Option<Dxva2>> = OnceLock::new();

pub fn dxva2() -> Option<&'static Dxva2> {
    DXVA2
        .get_or_init(|| unsafe {
            let lib = LoadLibraryA(s!("dxva2.dll")).ok()?;
            let get_count = GetProcAddress(lib, s!("GetNumberOfPhysicalMonitorsFromHMONITOR"))?;
            let get_monitors = GetProcAddress(lib, s!("GetPhysicalMonitorsFromHMONITOR"))?;
            let destroy_monitors = GetProcAddress(lib, s!("DestroyPhysicalMonitors"))?;
            let get_brightness = GetProcAddress(lib, s!("GetMonitorBrightness"))?;
            let set_brightness = GetProcAddress(lib, s!("SetMonitorBrightness"))?;
            let get_vcp = GetProcAddress(lib, s!("GetVCPFeatureAndVCPFeatureReply"));
            let set_vcp = GetProcAddress(lib, s!("SetVCPFeature"));

            Some(Dxva2 {
                get_count: std::mem::transmute(get_count),
                get_monitors: std::mem::transmute(get_monitors),
                destroy_monitors: std::mem::transmute(destroy_monitors),
                get_brightness: std::mem::transmute(get_brightness),
                set_brightness: std::mem::transmute(set_brightness),
                get_vcp: get_vcp.map(|f| std::mem::transmute(f)),
                set_vcp: set_vcp.map(|f| std::mem::transmute(f)),
            })
        })
        .as_ref()
}

#[derive(Clone, Debug, PartialEq)]
pub struct PhysicalDisplayInfo {
    pub name: String,
    pub current: u32,
    pub min: u32,
    pub max: u32,
    pub contrast: Option<u32>,
    pub input_code: Option<u32>,
}

pub const VCP_CONTRAST: u8 = 0x12;
pub const VCP_INPUT: u8 = 0x60;

pub const INPUT_SOURCES: &[(u32, &str)] = &[
    (0x11, "HDMI-1"),
    (0x12, "HDMI-2"),
    (0x0F, "DP-1"),
    (0x10, "DP-2"),
    (0x03, "DVI"),
    (0x01, "VGA"),
    (0x1B, "USB-C"),
];

pub fn input_label(code: u32) -> &'static str {
    INPUT_SOURCES
        .iter()
        .find(|(c, _)| *c == code)
        .map(|(_, s)| *s)
        .unwrap_or("Input")
}

pub fn next_input_code(cur: Option<u32>) -> u32 {
    if let Some(c) = cur {
        if let Some(pos) = INPUT_SOURCES.iter().position(|(k, _)| *k == c) {
            return INPUT_SOURCES[(pos + 1) % INPUT_SOURCES.len()].0;
        }
    }
    INPUT_SOURCES[0].0
}

/// Enumerate all physical DDC/CI monitors and their current brightness levels.
pub fn get_ddc_brightness_all() -> Vec<PhysicalDisplayInfo> {
    let Some(api) = dxva2() else { return Vec::new() };
    let mut results = Vec::new();

    struct Ctx<'a> {
        api: &'a Dxva2,
        results: &'a mut Vec<PhysicalDisplayInfo>,
    }

    unsafe extern "system" fn enum_proc(
        hmon: HMONITOR,
        _hdc: HDC,
        _rect: *mut RECT,
        lparam: LPARAM,
    ) -> BOOL {
        let ctx = unsafe { &mut *(lparam.0 as *mut Ctx) };

        let mut count = 0u32;
        if unsafe { (ctx.api.get_count)(hmon, &mut count) }.as_bool() && count > 0 {
            let mut monitors = vec![
                PhysicalMonitor {
                    handle: HANDLE(std::ptr::null_mut()),
                    desc: [0; 128],
                };
                count as usize
            ];
            if unsafe { (ctx.api.get_monitors)(hmon, count, monitors.as_mut_ptr()) }.as_bool() {
                for pm in &monitors {
                    let mut min = 0u32;
                    let mut cur = 0u32;
                    let mut max = 0u32;
                    if unsafe { (ctx.api.get_brightness)(pm.handle, &mut min, &mut cur, &mut max) }
                        .as_bool()
                    {
                        let name_len = pm.desc.iter().position(|&c| c == 0).unwrap_or(128);
                        let name = String::from_utf16_lossy(&pm.desc[..name_len]).trim().to_string();
                        let percent = if max > min {
                            ((cur.saturating_sub(min)) as f64 / (max - min) as f64 * 100.0).round()
                                as u32
                        } else {
                            cur
                        };
                        let mut contrast = None;
                        let mut input_code = None;
                        if let Some(get_vcp) = ctx.api.get_vcp {
                            let (mut vtype, mut vcur, mut vmax) = (0u32, 0u32, 0u32);
                            if unsafe { get_vcp(pm.handle, VCP_CONTRAST, &mut vtype, &mut vcur, &mut vmax) }.as_bool() {
                                let cpct = if vmax > 0 {
                                    (vcur as f64 / vmax as f64 * 100.0).round() as u32
                                } else {
                                    vcur
                                };
                                contrast = Some(cpct.min(100));
                            }
                            let (mut itype, mut icur, mut imax) = (0u32, 0u32, 0u32);
                            if unsafe { get_vcp(pm.handle, VCP_INPUT, &mut itype, &mut icur, &mut imax) }.as_bool() {
                                input_code = Some(icur & 0xFF);
                            }
                        }
                        ctx.results.push(PhysicalDisplayInfo {
                            name: if name.is_empty() { "External Monitor".into() } else { name },
                            current: percent.min(100),
                            min,
                            max,
                            contrast,
                            input_code,
                        });
                    }
                }
                unsafe {
                    let _ = (ctx.api.destroy_monitors)(count, monitors.as_ptr());
                }
            }
        }
        BOOL(1)
    }

    let mut ctx = Ctx {
        api,
        results: &mut results,
    };

    unsafe {
        let _ = EnumDisplayMonitors(
            None,
            None,
            Some(enum_proc),
            LPARAM(&mut ctx as *mut _ as isize),
        );
    }

    results
}

/// Set the brightness on all physical DDC/CI monitors matching percentage 0-100.
pub fn set_ddc_brightness_all(percent: u32) -> bool {
    let Some(api) = dxva2() else { return false };

    struct Context<'a> {
        api: &'a Dxva2,
        percent: u32,
        success: bool,
    }

    unsafe extern "system" fn enum_proc(
        hmon: HMONITOR,
        _hdc: HDC,
        _rect: *mut RECT,
        lparam: LPARAM,
    ) -> BOOL {
        let ctx = unsafe { &mut *(lparam.0 as *mut Context) };
        let mut count = 0u32;
        if unsafe { (ctx.api.get_count)(hmon, &mut count) }.as_bool() && count > 0 {
            let mut monitors = vec![
                PhysicalMonitor {
                    handle: HANDLE(std::ptr::null_mut()),
                    desc: [0; 128],
                };
                count as usize
            ];
            if unsafe { (ctx.api.get_monitors)(hmon, count, monitors.as_mut_ptr()) }.as_bool() {
                for pm in &monitors {
                    let mut min = 0u32;
                    let mut cur = 0u32;
                    let mut max = 0u32;
                    if unsafe { (ctx.api.get_brightness)(pm.handle, &mut min, &mut cur, &mut max) }
                        .as_bool()
                    {
                        let target = if max > min {
                            min + ((max - min) as f64 * (ctx.percent.min(100) as f64 / 100.0)).round()
                                as u32
                        } else {
                            ctx.percent.min(100)
                        };
                        if unsafe { (ctx.api.set_brightness)(pm.handle, target) }.as_bool() {
                            ctx.success = true;
                        }
                    }
                }
                unsafe {
                    let _ = (ctx.api.destroy_monitors)(count, monitors.as_ptr());
                }
            }
        }
        BOOL(1)
    }

    let mut ctx = Context {
        api,
        percent,
        success: false,
    };

    unsafe {
        let _ = EnumDisplayMonitors(
            None,
            None,
            Some(enum_proc),
            LPARAM(&mut ctx as *mut _ as isize),
        );
    }

    ctx.success
}

/// Set brightness on a specific physical DDC/CI monitor by index.
pub fn set_ddc_brightness_index(target_idx: usize, percent: u32) -> bool {
    let Some(api) = dxva2() else { return false };

    struct Context<'a> {
        api: &'a Dxva2,
        target_idx: usize,
        current_idx: usize,
        percent: u32,
        success: bool,
    }

    unsafe extern "system" fn enum_proc(
        hmon: HMONITOR,
        _hdc: HDC,
        _rect: *mut RECT,
        lparam: LPARAM,
    ) -> BOOL {
        let ctx = unsafe { &mut *(lparam.0 as *mut Context) };
        let mut count = 0u32;
        if unsafe { (ctx.api.get_count)(hmon, &mut count) }.as_bool() && count > 0 {
            let mut monitors = vec![
                PhysicalMonitor {
                    handle: HANDLE(std::ptr::null_mut()),
                    desc: [0; 128],
                };
                count as usize
            ];
            if unsafe { (ctx.api.get_monitors)(hmon, count, monitors.as_mut_ptr()) }.as_bool() {
                for pm in &monitors {
                    let mut min = 0u32;
                    let mut cur = 0u32;
                    let mut max = 0u32;
                    if unsafe { (ctx.api.get_brightness)(pm.handle, &mut min, &mut cur, &mut max) }
                        .as_bool()
                    {
                        if ctx.current_idx == ctx.target_idx {
                            let target = if max > min {
                                min + ((max - min) as f64 * (ctx.percent.min(100) as f64 / 100.0)).round()
                                    as u32
                            } else {
                                ctx.percent.min(100)
                            };
                            if unsafe { (ctx.api.set_brightness)(pm.handle, target) }.as_bool() {
                                ctx.success = true;
                            }
                        }
                        ctx.current_idx += 1;
                    }
                }
                unsafe {
                    let _ = (ctx.api.destroy_monitors)(count, monitors.as_ptr());
                }
            }
        }
        BOOL(1)
    }

    let mut ctx = Context {
        api,
        target_idx,
        current_idx: 0,
        percent,
        success: false,
    };

    unsafe {
        let _ = EnumDisplayMonitors(
            None,
            None,
            Some(enum_proc),
            LPARAM(&mut ctx as *mut _ as isize),
        );
    }

    ctx.success
}

/// Set a VCP feature on a specific physical DDC/CI monitor by index.
fn set_vcp_index(target_idx: usize, vcp_code: u8, value: u32, scale_pct: bool) -> bool {
    let Some(api) = dxva2() else { return false };
    let Some(set_vcp) = api.set_vcp else { return false };

    struct Context<'a> {
        api: &'a Dxva2,
        set_vcp: FnSetVCPFeature,
        target_idx: usize,
        current_idx: usize,
        vcp_code: u8,
        value: u32,
        scale_pct: bool,
        success: bool,
    }

    unsafe extern "system" fn enum_proc(
        hmon: HMONITOR,
        _hdc: HDC,
        _rect: *mut RECT,
        lparam: LPARAM,
    ) -> BOOL {
        let ctx = unsafe { &mut *(lparam.0 as *mut Context) };
        let mut count = 0u32;
        if unsafe { (ctx.api.get_count)(hmon, &mut count) }.as_bool() && count > 0 {
            let mut monitors = vec![
                PhysicalMonitor {
                    handle: HANDLE(std::ptr::null_mut()),
                    desc: [0; 128],
                };
                count as usize
            ];
            if unsafe { (ctx.api.get_monitors)(hmon, count, monitors.as_mut_ptr()) }.as_bool() {
                for pm in &monitors {
                    let mut min = 0u32;
                    let mut cur = 0u32;
                    let mut max = 0u32;
                    if unsafe { (ctx.api.get_brightness)(pm.handle, &mut min, &mut cur, &mut max) }
                        .as_bool()
                    {
                        if ctx.current_idx == ctx.target_idx {
                            let target = if ctx.scale_pct {
                                if let Some(get_vcp) = ctx.api.get_vcp {
                                    let (mut vt, mut vc, mut vmax) = (0u32, 0u32, 0u32);
                                    if unsafe { get_vcp(pm.handle, ctx.vcp_code, &mut vt, &mut vc, &mut vmax) }.as_bool() && vmax > 0 {
                                        (vmax as f64 * (ctx.value.min(100) as f64 / 100.0)).round() as u32
                                    } else {
                                        ctx.value.min(100)
                                    }
                                } else {
                                    ctx.value.min(100)
                                }
                            } else {
                                ctx.value
                            };
                            if unsafe { (ctx.set_vcp)(pm.handle, ctx.vcp_code, target) }.as_bool() {
                                ctx.success = true;
                            }
                        }
                        ctx.current_idx += 1;
                    }
                }
                unsafe {
                    let _ = (ctx.api.destroy_monitors)(count, monitors.as_ptr());
                }
            }
        }
        BOOL(1)
    }

    let mut ctx = Context {
        api,
        set_vcp,
        target_idx,
        current_idx: 0,
        vcp_code,
        value,
        scale_pct,
        success: false,
    };

    unsafe {
        let _ = EnumDisplayMonitors(
            None,
            None,
            Some(enum_proc),
            LPARAM(&mut ctx as *mut _ as isize),
        );
    }

    ctx.success
}

pub fn set_ddc_contrast_index(target_idx: usize, percent: u32) -> bool {
    set_vcp_index(target_idx, VCP_CONTRAST, percent, true)
}

pub fn set_ddc_input_index(target_idx: usize, input_code: u32) -> bool {
    set_vcp_index(target_idx, VCP_INPUT, input_code, false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dxva2_loads_safely() {
        // May be Some on Windows with graphics drivers, or None in headless environments,
        // but must never panic or crash.
        let _ = dxva2();
    }

    #[test]
    fn ddc_query_does_not_panic() {
        let displays = get_ddc_brightness_all();
        for d in &displays {
            assert!(d.current <= 100);
            assert!(d.min <= d.max);
        }
    }
}
