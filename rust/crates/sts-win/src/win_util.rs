use std::ffi::OsStr;
use std::io::Cursor;
use std::os::windows::ffi::OsStrExt;
use std::path::PathBuf;
use std::ptr;

use image::{ColorType, ImageEncoder};
use sts_core::models::RawBgraImage;
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, HGLOBAL, HWND, RECT};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromWindow, BITMAPINFOHEADER, BI_RGB, MONITORINFO,
    MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX};
use windows::Win32::System::Registry::{
    RegCreateKeyExW, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
    HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_OPTION_NON_VOLATILE, REG_SZ,
};
use windows::Win32::System::Threading::{
    GetCurrentProcess, OpenProcess, QueryFullProcessImageNameW, SetProcessWorkingSetSize,
    PROCESS_NAME_FORMAT, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Controls::Dialogs::{
    GetSaveFileNameW, OFN_OVERWRITEPROMPT, OFN_PATHMUSTEXIST, OPENFILENAMEW,
};
use windows::Win32::UI::Shell::{
    SHQueryUserNotificationState, ShellExecuteW, QUNS_BUSY, QUNS_PRESENTATION_MODE,
    QUNS_RUNNING_D3D_FULL_SCREEN,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetClassNameW, GetForegroundWindow, GetWindowLongW, GetWindowRect, GetWindowThreadProcessId,
    GWL_STYLE, SW_SHOWNORMAL, WS_CAPTION,
};

const CF_UNICODETEXT: u32 = 13;
const CF_DIB: u32 = 8;
const RUN_SUBKEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
const RUN_VALUE: &str = "CircleToSearchForWindows";

pub fn to_wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
}

pub fn private_memory_mb() -> f64 {
    unsafe {
        let mut pmc = PROCESS_MEMORY_COUNTERS_EX::default();
        pmc.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
        if GetProcessMemoryInfo(
            GetCurrentProcess(),
            &mut pmc as *mut _ as *mut _,
            pmc.cb,
        )
        .is_ok()
        {
            pmc.PrivateUsage as f64 / 1_048_576.0
        } else {
            0.0
        }
    }
}

pub fn trim_working_set() {
    unsafe {
        let _ = SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX);
    }
}

pub fn open_url(url: &str) {
    let op = to_wide("open");
    let target = to_wide(url);
    unsafe {
        ShellExecuteW(
            None,
            PCWSTR(op.as_ptr()),
            PCWSTR(target.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        );
    }
}

pub fn copy_text_to_clipboard(owner: HWND, text: &str) -> Result<(), String> {
    let wide = to_wide(text);
    let byte_len = wide.len() * 2;
    unsafe {
        OpenClipboard(Some(owner)).map_err(|e| format!("OpenClipboard: {e}"))?;
        let res = (|| -> Result<(), String> {
            EmptyClipboard().map_err(|e| format!("EmptyClipboard: {e}"))?;
            let hmem: HGLOBAL = GlobalAlloc(GMEM_MOVEABLE, byte_len)
                .map_err(|e| format!("GlobalAlloc: {e}"))?;
            let ptr = GlobalLock(hmem) as *mut u16;
            if ptr.is_null() {
                return Err("GlobalLock failed".into());
            }
            ptr::copy_nonoverlapping(wide.as_ptr(), ptr, wide.len());
            let _ = GlobalUnlock(hmem);
            let _ = SetClipboardData(CF_UNICODETEXT, Some(windows::Win32::Foundation::HANDLE(hmem.0)))
                .map_err(|e| format!("SetClipboardData: {e}"))?;
            Ok(())
        })();
        let _ = CloseClipboard();
        res
    }
}

pub fn copy_bgra_to_clipboard(owner: HWND, img: &RawBgraImage) -> Result<(), String> {
    let w = img.width as usize;
    let h = img.height as usize;
    if w == 0 || h == 0 {
        return Err("Selection has no pixels.".into());
    }

    // Encode RGBA PNG to preserve alpha transparency (especially for Lasso cutouts)
    // in modern apps while also publishing a white-composited CF_DIB for legacy apps.
    let mut rgba = vec![0u8; w * h * 4];
    for y in 0..h {
        let src_row = &img.data[y * img.stride..y * img.stride + w * 4];
        let dst_row = &mut rgba[y * w * 4..(y + 1) * w * 4];
        for x in 0..w {
            let i = x * 4;
            dst_row[i] = src_row[i + 2];
            dst_row[i + 1] = src_row[i + 1];
            dst_row[i + 2] = src_row[i];
            dst_row[i + 3] = src_row[i + 3];
        }
    }
    let mut png_bytes = Vec::new();
    let png_ok = image::codecs::png::PngEncoder::new(Cursor::new(&mut png_bytes))
        .write_image(&rgba, img.width, img.height, ColorType::Rgba8.into())
        .is_ok();

    let header_size = std::mem::size_of::<BITMAPINFOHEADER>();
    let row_bytes = w * 4;
    let total = header_size + row_bytes * h;

    let bmi = BITMAPINFOHEADER {
        biSize: header_size as u32,
        biWidth: w as i32,
        biHeight: h as i32, // bottom-up DIB for maximum clipboard compatibility
        biPlanes: 1,
        biBitCount: 32,
        biCompression: BI_RGB.0,
        biSizeImage: (row_bytes * h) as u32,
        ..Default::default()
    };

    let png_fmt_name = to_wide("PNG");

    unsafe {
        let png_fmt = RegisterClipboardFormatW(PCWSTR(png_fmt_name.as_ptr()));
        OpenClipboard(Some(owner)).map_err(|e| format!("OpenClipboard: {e}"))?;
        let res = (|| -> Result<(), String> {
            EmptyClipboard().map_err(|e| format!("EmptyClipboard: {e}"))?;

            if png_ok && png_fmt != 0 && !png_bytes.is_empty() {
                if let Ok(hpng) = GlobalAlloc(GMEM_MOVEABLE, png_bytes.len()) {
                    let dst = GlobalLock(hpng) as *mut u8;
                    if !dst.is_null() {
                        ptr::copy_nonoverlapping(png_bytes.as_ptr(), dst, png_bytes.len());
                        let _ = GlobalUnlock(hpng);
                        let _ = SetClipboardData(
                            png_fmt,
                            Some(windows::Win32::Foundation::HANDLE(hpng.0)),
                        );
                    }
                }
            }

            let hmem: HGLOBAL = GlobalAlloc(GMEM_MOVEABLE, total)
                .map_err(|e| format!("GlobalAlloc: {e}"))?;
            let dst = GlobalLock(hmem) as *mut u8;
            if dst.is_null() {
                return Err("GlobalLock failed".into());
            }
            ptr::copy_nonoverlapping(&bmi as *const _ as *const u8, dst, header_size);
            let pixels = dst.add(header_size);
            for y in 0..h {
                // Bottom-up row order; composite transparent pixels onto white so legacy DIB consumers
                // don't show black boxes around lasso selections.
                let src_row = &img.data[(h - 1 - y) * img.stride..(h - 1 - y) * img.stride + row_bytes];
                let dst_row = std::slice::from_raw_parts_mut(pixels.add(y * row_bytes), row_bytes);
                for x in 0..w {
                    let i = x * 4;
                    let a = src_row[i + 3] as u32;
                    if a == 255 {
                        dst_row[i..i + 4].copy_from_slice(&src_row[i..i + 4]);
                    } else {
                        let inv = 255 - a;
                        dst_row[i] = ((src_row[i] as u32 * a + 255 * inv) / 255) as u8;
                        dst_row[i + 1] = ((src_row[i + 1] as u32 * a + 255 * inv) / 255) as u8;
                        dst_row[i + 2] = ((src_row[i + 2] as u32 * a + 255 * inv) / 255) as u8;
                        dst_row[i + 3] = 255;
                    }
                }
            }
            let _ = GlobalUnlock(hmem);
            let _ = SetClipboardData(CF_DIB, Some(windows::Win32::Foundation::HANDLE(hmem.0)))
                .map_err(|e| format!("SetClipboardData: {e}"))?;
            Ok(())
        })();
        let _ = CloseClipboard();
        res
    }
}

pub fn startup_is_enabled() -> bool {
    let subkey = to_wide(RUN_SUBKEY);
    let val = to_wide(RUN_VALUE);
    unsafe {
        let mut hkey = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, PCWSTR(subkey.as_ptr()), Some(0), KEY_READ, &mut hkey).is_err() {
            return false;
        }
        let mut size = 0u32;
        let ok = RegQueryValueExW(hkey, PCWSTR(val.as_ptr()), None, None, None, Some(&mut size)).is_ok() && size > 2;
        let _ = windows::Win32::System::Registry::RegCloseKey(hkey);
        ok
    }
}

pub fn startup_set_enabled(enabled: bool) -> Result<(), String> {
    let subkey = to_wide(RUN_SUBKEY);
    let val = to_wide(RUN_VALUE);
    unsafe {
        let mut hkey = HKEY::default();
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            Some(0),
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_WRITE,
            None,
            &mut hkey,
            None,
        )
        .ok()
        .map_err(|e| format!("RegCreateKeyExW: {e}"))?;

        let res = if !enabled {
            let _ = RegDeleteValueW(hkey, PCWSTR(val.as_ptr()));
            Ok(())
        } else {
            let exe = std::env::current_exe().map_err(|e| format!("current_exe: {e}"))?;
            let cmd = format!("\"{}\"", exe.display());
            let wide = to_wide(&cmd);
            let bytes = std::slice::from_raw_parts(wide.as_ptr() as *const u8, wide.len() * 2);
            RegSetValueExW(hkey, PCWSTR(val.as_ptr()), Some(0), REG_SZ, Some(bytes))
                .ok()
                .map_err(|e| format!("RegSetValueExW: {e}"))
        };
        let _ = windows::Win32::System::Registry::RegCloseKey(hkey);
        res
    }
}

pub fn startup_refresh_if_enabled() {
    if startup_is_enabled() {
        let _ = startup_set_enabled(true);
    }
}

pub fn encode_bgra_to_png(img: &RawBgraImage) -> Result<Vec<u8>, String> {
    let w = img.width as usize;
    let h = img.height as usize;
    if w == 0 || h == 0 {
        return Err("Image has no pixels.".into());
    }
    let mut rgba = vec![0u8; w * h * 4];
    for y in 0..h {
        let src_row = &img.data[y * img.stride..y * img.stride + w * 4];
        let dst_row = &mut rgba[y * w * 4..(y + 1) * w * 4];
        for x in 0..w {
            let i = x * 4;
            dst_row[i] = src_row[i + 2];
            dst_row[i + 1] = src_row[i + 1];
            dst_row[i + 2] = src_row[i];
            dst_row[i + 3] = src_row[i + 3];
        }
    }
    let mut png_bytes = Vec::new();
    image::codecs::png::PngEncoder::new(Cursor::new(&mut png_bytes))
        .write_image(&rgba, img.width, img.height, ColorType::Rgba8.into())
        .map_err(|e| format!("PNG encode failed: {e}"))?;
    Ok(png_bytes)
}

pub fn save_bgra_as_png_dialog(owner: HWND, img: &RawBgraImage) -> Result<Option<PathBuf>, String> {
    let png_bytes = encode_bgra_to_png(img)?;
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let default_name = format!("ScreenToSearch-{secs}.png");
    let mut file_buf = vec![0u16; 1024];
    for (i, ch) in default_name.encode_utf16().enumerate().take(file_buf.len() - 1) {
        file_buf[i] = ch;
    }

    let filter: Vec<u16> = "PNG Image (*.png)\0*.png\0All Files (*.*)\0*.*\0\0"
        .encode_utf16()
        .collect();
    let def_ext = to_wide("png");
    let title = to_wide("Save Capture as PNG");

    let mut ofn = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: owner,
        lpstrFilter: PCWSTR(filter.as_ptr()),
        nFilterIndex: 1,
        lpstrFile: PWSTR(file_buf.as_mut_ptr()),
        nMaxFile: file_buf.len() as u32,
        lpstrTitle: PCWSTR(title.as_ptr()),
        lpstrDefExt: PCWSTR(def_ext.as_ptr()),
        Flags: OFN_OVERWRITEPROMPT | OFN_PATHMUSTEXIST,
        ..Default::default()
    };

    let ok = unsafe { GetSaveFileNameW(&mut ofn).as_bool() };
    if !ok {
        return Ok(None);
    }
    let len = file_buf.iter().position(|&c| c == 0).unwrap_or(file_buf.len());
    let path = PathBuf::from(String::from_utf16_lossy(&file_buf[..len]));
    std::fs::write(&path, &png_bytes).map_err(|e| format!("Write {}: {e}", path.display()))?;
    Ok(Some(path))
}

/// Returns the foreground window's executable basename (e.g. `"valorant.exe"`).
pub fn foreground_process_name() -> Option<String> {
    unsafe {
        let fg = GetForegroundWindow();
        if fg.is_invalid() {
            return None;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(fg, Some(&mut pid));
        if pid == 0 || pid == std::process::id() {
            return None;
        }
        let Ok(proc_h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return None;
        };
        let mut buf = [0u16; 512];
        let mut size = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(proc_h, PROCESS_NAME_FORMAT(0), PWSTR(buf.as_mut_ptr()), &mut size).is_ok();
        let _ = CloseHandle(proc_h);
        if !ok || size == 0 {
            return None;
        }
        let full = String::from_utf16_lossy(&buf[..size as usize]);
        std::path::Path::new(&full)
            .file_name()
            .and_then(|s| s.to_str())
            .map(|s| s.to_string())
    }
}

/// Returns true when a fullscreen exclusive/borderless app or game owns the screen.
/// Maximized normal desktop windows (Chrome, VS Code, Explorer) return false.
pub fn is_foreground_fullscreen_app() -> bool {
    unsafe {
        if let Ok(state) = SHQueryUserNotificationState() {
            if state == QUNS_RUNNING_D3D_FULL_SCREEN
                || state == QUNS_BUSY
                || state == QUNS_PRESENTATION_MODE
            {
                return true;
            }
        }
        let fg = GetForegroundWindow();
        if fg.is_invalid() {
            return false;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(fg, Some(&mut pid));
        if pid == std::process::id() {
            return false;
        }
        let mut cls = [0u16; 64];
        let clen = GetClassNameW(fg, &mut cls) as usize;
        if clen > 0 {
            let class_name = String::from_utf16_lossy(&cls[..clen]);
            if matches!(
                class_name.as_str(),
                "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd" | "Windows.UI.Core.CoreWindow"
            ) {
                return false;
            }
        }
        let style = GetWindowLongW(fg, GWL_STYLE) as u32;
        // Normal windows with title bars aren't fullscreen borderless games.
        if (style & WS_CAPTION.0) == WS_CAPTION.0 {
            return false;
        }
        let mut wr = RECT::default();
        if GetWindowRect(fg, &mut wr).is_err() {
            return false;
        }
        let hmon = MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !GetMonitorInfoW(hmon, &mut mi).as_bool() {
            return false;
        }
        let mr = mi.rcMonitor;
        wr.left <= mr.left && wr.top <= mr.top && wr.right >= mr.right && wr.bottom >= mr.bottom
    }
}

#[allow(dead_code)]
pub fn _suppress_unused(_: Option<PWSTR>) {}
