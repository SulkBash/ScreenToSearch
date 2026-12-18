use std::ptr;
use std::time::Instant;

use sts_core::models::{PointI, RawBgraImage, RectI};
use windows::core::{BOOL, PCWSTR};
use windows::Win32::Foundation::{LPARAM, RECT};
use windows::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, EnumDisplayMonitors,
    EnumDisplaySettingsW, GetDC, GetMonitorInfoW, ReleaseDC, SelectObject, BITMAPINFO,
    BITMAPINFOHEADER, BI_RGB, DEVMODEW, DIB_RGB_COLORS, ENUM_CURRENT_SETTINGS, HDC, HMONITOR,
    MONITORINFOEXW, SRCCOPY,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct MonitorInfo {
    pub device_name: String,
    pub bounds: RectI,
    pub is_primary: bool,
    pub dpi_x: u32,
    pub dpi_y: u32,
    pub rotation_degrees: u32,
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct MonitorFrame {
    pub monitor: MonitorInfo,
    pub image: RawBgraImage,
    pub capture_ms: f64,
}

pub fn enumerate_monitors() -> Vec<MonitorInfo> {
    let mut monitors: Vec<MonitorInfo> = Vec::new();
    unsafe {
        let ptr = &mut monitors as *mut Vec<MonitorInfo>;
        let _ = EnumDisplayMonitors(None, None, Some(monitor_enum_proc), LPARAM(ptr as isize));
    }
    monitors
}

unsafe extern "system" fn monitor_enum_proc(
    hmon: HMONITOR,
    _hdc: HDC,
    _rect: *mut RECT,
    lparam: LPARAM,
) -> BOOL {
    let list = unsafe { &mut *(lparam.0 as *mut Vec<MonitorInfo>) };
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
    if unsafe { GetMonitorInfoW(hmon, &mut info as *mut _ as *mut _) }.as_bool() {
        let r = info.monitorInfo.rcMonitor;
        let bounds = RectI::from_ltrb(r.left, r.top, r.right, r.bottom);
        let is_primary = (info.monitorInfo.dwFlags & 1) != 0;
        let name_len = info.szDevice.iter().position(|&c| c == 0).unwrap_or(info.szDevice.len());
        let device_name = String::from_utf16_lossy(&info.szDevice[..name_len]);

        let mut dpi_x = 96u32;
        let mut dpi_y = 96u32;
        if unsafe { GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) }.is_err() {
            dpi_x = 96;
            dpi_y = 96;
        }

        let mut dm = DEVMODEW::default();
        dm.dmSize = std::mem::size_of::<DEVMODEW>() as u16;
        let rotation_degrees = if unsafe {
            EnumDisplaySettingsW(PCWSTR(info.szDevice.as_ptr()), ENUM_CURRENT_SETTINGS, &mut dm)
        }
        .as_bool()
        {
            unsafe { dm.Anonymous1.Anonymous2.dmDisplayOrientation.0 * 90 }
        } else {
            0
        };

        list.push(MonitorInfo {
            device_name,
            bounds,
            is_primary,
            dpi_x,
            dpi_y,
            rotation_degrees,
        });
    }
    BOOL(1)
}

pub fn capture_region(bounds: RectI) -> Result<RawBgraImage, String> {
    if bounds.is_empty() {
        return Err("Capture region is empty.".into());
    }
    let width = bounds.width as usize;
    let height = bounds.height as usize;
    let stride = width * 4;
    let mut raw = vec![0u8; height * stride];

    unsafe {
        let screen_dc = GetDC(None);
        if screen_dc.is_invalid() {
            return Err("GetDC(NULL) failed.".into());
        }
        let mem_dc = CreateCompatibleDC(Some(screen_dc));
        if mem_dc.is_invalid() {
            ReleaseDC(None, screen_dc);
            return Err("CreateCompatibleDC failed.".into());
        }

        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: bounds.width,
                biHeight: -bounds.height, // top-down 32bpp BGRA
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };

        let mut bits: *mut std::ffi::c_void = ptr::null_mut();
        let hbmp_res = CreateDIBSection(Some(mem_dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0);
        let result: Result<(), String> = match hbmp_res {
            Ok(hbmp) if !hbmp.is_invalid() && !bits.is_null() => {
                let old = SelectObject(mem_dc, hbmp.into());
                let blt_ok = BitBlt(
                    mem_dc,
                    0,
                    0,
                    bounds.width,
                    bounds.height,
                    Some(screen_dc),
                    bounds.x,
                    bounds.y,
                    SRCCOPY,
                );
                if blt_ok.is_ok() {
                    ptr::copy_nonoverlapping(bits as *const u8, raw.as_mut_ptr(), raw.len());
                    // Ensure alpha channel is 255 for opaque display/OCR.
                    for px in raw.chunks_exact_mut(4) {
                        px[3] = 255;
                    }
                    SelectObject(mem_dc, old);
                    let _ = DeleteObject(hbmp.into());
                    Ok(())
                } else {
                    SelectObject(mem_dc, old);
                    let _ = DeleteObject(hbmp.into());
                    Err("BitBlt failed.".into())
                }
            }
            _ => Err("CreateDIBSection failed.".into()),
        };

        let _ = DeleteDC(mem_dc);
        ReleaseDC(None, screen_dc);
        result?;
    }

    Ok(RawBgraImage {
        data: raw,
        width: bounds.width as u32,
        height: bounds.height as u32,
        stride,
    })
}

pub fn capture_monitor(monitor: &MonitorInfo) -> Result<MonitorFrame, String> {
    let start = Instant::now();
    let image = capture_region(monitor.bounds)?;
    Ok(MonitorFrame {
        monitor: monitor.clone(),
        image,
        capture_ms: start.elapsed().as_secs_f64() * 1000.0,
    })
}

pub fn capture_all_monitors(cursor: PointI) -> Result<Vec<MonitorFrame>, String> {
    let mut monitors = enumerate_monitors();
    if monitors.is_empty() {
        return Err("No monitors detected.".into());
    }
    // Put the monitor containing the cursor first.
    monitors.sort_by_key(|m| !m.bounds.contains_pt(cursor.x, cursor.y));

    if monitors.len() == 1 {
        return Ok(vec![capture_monitor(&monitors[0])?]);
    }

    std::thread::scope(|s| {
        let handles: Vec<_> = monitors
            .iter()
            .map(|m| s.spawn(move || capture_monitor(m)))
            .collect();
        let mut out = Vec::with_capacity(handles.len());
        for h in handles {
            out.push(h.join().map_err(|_| "Monitor capture panicked".to_string())??);
        }
        Ok(out)
    })
}
