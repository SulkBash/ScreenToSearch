use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::ptr;

use sts_core::models::RawBgraImage;
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{HGLOBAL, HWND};
use windows::Win32::Graphics::Gdi::{BITMAPINFOHEADER, BI_RGB};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX};
use windows::Win32::System::Registry::{
    RegCreateKeyExW, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
    HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_OPTION_NON_VOLATILE, REG_SZ,
};
use windows::Win32::System::Threading::{GetCurrentProcess, SetProcessWorkingSetSize};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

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

    unsafe {
        OpenClipboard(Some(owner)).map_err(|e| format!("OpenClipboard: {e}"))?;
        let res = (|| -> Result<(), String> {
            EmptyClipboard().map_err(|e| format!("EmptyClipboard: {e}"))?;
            let hmem: HGLOBAL = GlobalAlloc(GMEM_MOVEABLE, total)
                .map_err(|e| format!("GlobalAlloc: {e}"))?;
            let dst = GlobalLock(hmem) as *mut u8;
            if dst.is_null() {
                return Err("GlobalLock failed".into());
            }
            ptr::copy_nonoverlapping(&bmi as *const _ as *const u8, dst, header_size);
            let pixels = dst.add(header_size);
            for y in 0..h {
                // Bottom-up row order
                let src_row = (h - 1 - y) * img.stride;
                let dst_row = y * row_bytes;
                ptr::copy_nonoverlapping(img.data.as_ptr().add(src_row), pixels.add(dst_row), row_bytes);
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

#[allow(dead_code)]
pub fn _suppress_unused(_: Option<PWSTR>) {}
