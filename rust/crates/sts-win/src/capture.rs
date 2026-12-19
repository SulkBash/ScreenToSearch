use std::collections::HashMap;
use std::ptr;
use std::time::Instant;

use sts_core::models::{PointI, RawBgraImage, RectI};
use windows::core::{Interface, BOOL, PCWSTR};
use windows::Win32::Devices::Display::{
    DisplayConfigGetDeviceInfo, GetDisplayConfigBufferSizes, QueryDisplayConfig,
    DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO,
    DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL, DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
    DISPLAYCONFIG_DEVICE_INFO_HEADER, DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO,
    DISPLAYCONFIG_MODE_INFO, DISPLAYCONFIG_PATH_INFO, DISPLAYCONFIG_SDR_WHITE_LEVEL,
    DISPLAYCONFIG_SOURCE_DEVICE_NAME, QDC_ONLY_ACTIVE_PATHS,
};
use windows::Win32::Foundation::{LPARAM, RECT, WIN32_ERROR};
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL_11_0};
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D,
    D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAPPED_SUBRESOURCE,
    D3D11_MAP_READ, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R16G16B16A16_FLOAT,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, IDXGIAdapter, IDXGIFactory1, IDXGIOutput1, IDXGIOutput5,
    IDXGIOutputDuplication, DXGI_ERROR_WAIT_TIMEOUT, DXGI_OUTDUPL_FRAME_INFO,
};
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
    pub hdr_enabled: bool,
    pub sdr_white_scale: f32,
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
    let hdr_map = query_hdr_info_by_device();
    for m in &mut monitors {
        if let Some(&(hdr_enabled, sdr_white_scale)) = hdr_map.get(&m.device_name) {
            m.hdr_enabled = hdr_enabled;
            m.sdr_white_scale = sdr_white_scale;
        }
    }
    monitors
}

fn query_hdr_info_by_device() -> HashMap<String, (bool, f32)> {
    let mut map = HashMap::new();
    unsafe {
        let mut path_count = 0u32;
        let mut mode_count = 0u32;
        if GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut path_count, &mut mode_count)
            != WIN32_ERROR(0)
            || path_count == 0
        {
            return map;
        }
        let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); path_count as usize];
        let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); mode_count as usize];
        if QueryDisplayConfig(
            QDC_ONLY_ACTIVE_PATHS,
            &mut path_count,
            paths.as_mut_ptr(),
            &mut mode_count,
            modes.as_mut_ptr(),
            None,
        ) != WIN32_ERROR(0)
        {
            return map;
        }
        paths.truncate(path_count as usize);

        for path in &paths {
            let mut src_name = DISPLAYCONFIG_SOURCE_DEVICE_NAME {
                header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                    r#type: DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
                    size: std::mem::size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32,
                    adapterId: path.sourceInfo.adapterId,
                    id: path.sourceInfo.id,
                },
                ..Default::default()
            };
            if DisplayConfigGetDeviceInfo(&mut src_name.header) != 0 {
                continue;
            }
            let len = src_name
                .viewGdiDeviceName
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(src_name.viewGdiDeviceName.len());
            let device_name = String::from_utf16_lossy(&src_name.viewGdiDeviceName[..len]);

            let mut adv = DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO {
                header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                    r#type: DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO,
                    size: std::mem::size_of::<DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO>() as u32,
                    adapterId: path.targetInfo.adapterId,
                    id: path.targetInfo.id,
                },
                ..Default::default()
            };
            let hdr_enabled = if DisplayConfigGetDeviceInfo(&mut adv.header) == 0 {
                // Bit 1 of Anonymous.value is advancedColorEnabled.
                (adv.Anonymous.value & 0x2) != 0
            } else {
                false
            };

            let mut sdr_white_scale = 1.0f32;
            if hdr_enabled {
                let mut sdr = DISPLAYCONFIG_SDR_WHITE_LEVEL {
                    header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                        r#type: DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL,
                        size: std::mem::size_of::<DISPLAYCONFIG_SDR_WHITE_LEVEL>() as u32,
                        adapterId: path.targetInfo.adapterId,
                        id: path.targetInfo.id,
                    },
                    ..Default::default()
                };
                if DisplayConfigGetDeviceInfo(&mut sdr.header) == 0 && sdr.SDRWhiteLevel >= 1000 {
                    sdr_white_scale = (sdr.SDRWhiteLevel as f32 / 1000.0).clamp(1.0, 12.5);
                }
            }

            map.insert(device_name, (hdr_enabled, sdr_white_scale));
        }
    }
    map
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
            hdr_enabled: false,
            sdr_white_scale: 1.0,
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

/// Captures an HDR-enabled Windows monitor using DXGI Desktop Duplication (`DuplicateOutput1`)
/// with scRGB (`R16G16B16A16_FLOAT`) -> SDR sRGB tone-mapping so HDR displays are not washed out.
fn capture_monitor_dxgi_hdr(monitor: &MonitorInfo) -> Result<RawBgraImage, String> {
    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1().map_err(|e| format!("DXGIFactory: {e}"))?;
        let mut adapter_idx = 0u32;
        while let Ok(adapter) = factory.EnumAdapters1(adapter_idx) {
            adapter_idx += 1;
            let mut out_idx = 0u32;
            while let Ok(output) = adapter.EnumOutputs(out_idx) {
                out_idx += 1;
                let Ok(desc) = output.GetDesc() else { continue };
                let len = desc
                    .DeviceName
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(desc.DeviceName.len());
                let name = String::from_utf16_lossy(&desc.DeviceName[..len]);
                if !name.eq_ignore_ascii_case(&monitor.device_name) {
                    continue;
                }

                let base_adapter: IDXGIAdapter = adapter.cast().map_err(|e| format!("cast adapter: {e}"))?;
                let mut device: Option<ID3D11Device> = None;
                let mut context: Option<ID3D11DeviceContext> = None;
                let levels = [D3D_FEATURE_LEVEL_11_0];
                D3D11CreateDevice(
                    &base_adapter,
                    D3D_DRIVER_TYPE_UNKNOWN,
                    windows::Win32::Foundation::HMODULE::default(),
                    D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                    Some(&levels),
                    D3D11_SDK_VERSION,
                    Some(&mut device),
                    None,
                    Some(&mut context),
                )
                .map_err(|e| format!("D3D11CreateDevice: {e}"))?;

                let device = device.ok_or("D3D11 device missing")?;
                let context = context.ok_or("D3D11 context missing")?;

                let dupl: IDXGIOutputDuplication = if let Ok(out5) = output.cast::<IDXGIOutput5>() {
                    let fmts: [DXGI_FORMAT; 2] = [
                        DXGI_FORMAT_R16G16B16A16_FLOAT,
                        DXGI_FORMAT_B8G8R8A8_UNORM,
                    ];
                    out5.DuplicateOutput1(&device, 0, &fmts)
                        .map_err(|e| format!("DuplicateOutput1: {e}"))?
                } else {
                    let out1: IDXGIOutput1 = output.cast().map_err(|e| format!("IDXGIOutput1: {e}"))?;
                    out1.DuplicateOutput(&device)
                        .map_err(|e| format!("DuplicateOutput: {e}"))?
                };

                // Acquire a presented desktop frame. Right after DuplicateOutput/DuplicateOutput1,
                // the first AcquireNextFrame call commonly returns S_OK with LastPresentTime == 0
                // (pointer/metadata only) and an all-black surface; skip those until DWM actually
                // presents desktop pixels.
                let deadline = Instant::now() + std::time::Duration::from_millis(350);
                loop {
                    let remaining_ms = deadline
                        .saturating_duration_since(Instant::now())
                        .as_millis()
                        .min(120) as u32;
                    if remaining_ms == 0 {
                        return Err("DXGI AcquireNextFrame timed out waiting for desktop frame".into());
                    }
                    let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
                    let mut resource = None;
                    match dupl.AcquireNextFrame(remaining_ms, &mut info, &mut resource) {
                        Ok(()) => {
                            if info.LastPresentTime == 0 || info.AccumulatedFrames == 0 {
                                let _ = dupl.ReleaseFrame();
                                continue;
                            }
                            let res = (|| -> Result<RawBgraImage, String> {
                                let desktop_res = resource.ok_or("Empty desktop resource")?;
                                let tex: ID3D11Texture2D = desktop_res
                                    .cast()
                                    .map_err(|e| format!("cast Texture2D: {e}"))?;
                                let mut td = D3D11_TEXTURE2D_DESC::default();
                                tex.GetDesc(&mut td);
                                if td.Width as i32 != monitor.bounds.width
                                    || td.Height as i32 != monitor.bounds.height
                                {
                                    return Err("DXGI output size differs from monitor bounds".into());
                                }
                                let staging_desc = D3D11_TEXTURE2D_DESC {
                                    Width: td.Width,
                                    Height: td.Height,
                                    MipLevels: 1,
                                    ArraySize: 1,
                                    Format: td.Format,
                                    SampleDesc: td.SampleDesc,
                                    Usage: D3D11_USAGE_STAGING,
                                    BindFlags: 0,
                                    CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                                    MiscFlags: 0,
                                };
                                let mut staging: Option<ID3D11Texture2D> = None;
                                device
                                    .CreateTexture2D(&staging_desc, None, Some(&mut staging))
                                    .map_err(|e| format!("CreateTexture2D staging: {e}"))?;
                                let staging = staging.ok_or("staging texture missing")?;
                                context.CopyResource(&staging, &tex);

                                let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
                                context
                                    .Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
                                    .map_err(|e| format!("Map staging: {e}"))?;
                                let w = td.Width as usize;
                                let h = td.Height as usize;
                                let stride = w * 4;
                                let mut out = vec![0u8; h * stride];

                                let copy_res = if td.Format == DXGI_FORMAT_R16G16B16A16_FLOAT {
                                    let inv_white = 1.0f32 / monitor.sdr_white_scale.max(1.0);
                                    let lut = build_f16_srgb_lut(inv_white);
                                    for y in 0..h {
                                        let src_ptr = (mapped.pData as *const u8)
                                            .add(y * mapped.RowPitch as usize)
                                            as *const u16;
                                        let src = std::slice::from_raw_parts(src_ptr, w * 4);
                                        let dst = &mut out[y * stride..(y + 1) * stride];
                                        for x in 0..w {
                                            let si = x * 4;
                                            let di = x * 4;
                                            dst[di] = lut[src[si + 2] as usize];
                                            dst[di + 1] = lut[src[si + 1] as usize];
                                            dst[di + 2] = lut[src[si] as usize];
                                            dst[di + 3] = 255;
                                        }
                                    }
                                    Ok(())
                                } else if td.Format == DXGI_FORMAT_B8G8R8A8_UNORM {
                                    for y in 0..h {
                                        let src = std::slice::from_raw_parts(
                                            (mapped.pData as *const u8)
                                                .add(y * mapped.RowPitch as usize),
                                            stride,
                                        );
                                        let dst = &mut out[y * stride..(y + 1) * stride];
                                        dst.copy_from_slice(src);
                                        for px in dst.chunks_exact_mut(4) {
                                            px[3] = 255;
                                        }
                                    }
                                    Ok(())
                                } else {
                                    Err(format!("Unsupported DXGI format {:?}", td.Format))
                                };

                                context.Unmap(&staging, 0);
                                copy_res?;
                                Ok(RawBgraImage {
                                    data: out,
                                    width: td.Width,
                                    height: td.Height,
                                    stride,
                                })
                            })();
                            let _ = dupl.ReleaseFrame();
                            return res;
                        }
                        Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT => continue,
                        Err(e) => return Err(format!("AcquireNextFrame: {e}")),
                    }
                }
            }
        }
    }
    Err("Matching DXGI output not found".into())
}

#[inline]
fn f16_to_f32(bits: u16) -> f32 {
    let sign = ((bits >> 15) as u32) << 31;
    let exp = ((bits >> 10) & 0x1F) as u32;
    let frac = (bits & 0x3FF) as u32;
    let f_bits = if exp == 0 {
        if frac == 0 {
            sign
        } else {
            // Subnormal half-float
            let mut m = frac;
            let mut e = 127i32 - 14;
            while (m & 0x400) == 0 {
                m <<= 1;
                e -= 1;
            }
            m &= 0x3FF;
            sign | ((e as u32) << 23) | (m << 13)
        }
    } else if exp == 31 {
        sign | (0xFF << 23) | (frac << 13)
    } else {
        sign | ((exp + (127 - 15)) << 23) | (frac << 13)
    };
    f32::from_bits(f_bits)
}

#[inline]
fn linear_to_srgb_u8(v: f32) -> u8 {
    if !v.is_finite() || v <= 0.0 {
        return 0;
    }
    // Preserve exact SDR UI colors in [0, 1] after SDR white-level normalization.
    let c = v.min(1.0);
    let s = if c <= 0.0031308 {
        12.92 * c
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    };
    (s * 255.0 + 0.5).clamp(0.0, 255.0) as u8
}

#[inline]
fn build_f16_srgb_lut(inv_white: f32) -> Vec<u8> {
    let mut lut = vec![0u8; 65536];
    // Only positive finite half-floats (0x0001..0x7C00) map to non-zero sRGB values.
    for bits in 1u16..0x7C00 {
        lut[bits as usize] = linear_to_srgb_u8(f16_to_f32(bits) * inv_white);
    }
    lut
}

pub fn capture_monitor(monitor: &MonitorInfo) -> Result<MonitorFrame, String> {
    let start = Instant::now();
    let image = if monitor.hdr_enabled {
        capture_monitor_dxgi_hdr(monitor).or_else(|_| capture_region(monitor.bounds))?
    } else {
        capture_region(monitor.bounds)?
    };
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn f16_srgb_lut_matches_direct_conversion() {
        let inv_white = 1.0f32 / 4.25;
        let lut = build_f16_srgb_lut(inv_white);
        for bits in 0..=u16::MAX {
            let expected = linear_to_srgb_u8(f16_to_f32(bits) * inv_white);
            assert_eq!(lut[bits as usize], expected, "mismatch for f16 bits {bits:#06x}");
        }
    }
}
