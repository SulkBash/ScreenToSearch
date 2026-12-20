use std::ptr;

use sts_core::models::RawBgraImage;
use sts_core::ocr::preprocess::resize_bgra;
use windows::Win32::Foundation::SIZE;
use windows::Win32::Graphics::Gdi::{AC_SRC_ALPHA, AC_SRC_OVER, BLENDFUNCTION};
use windows::Win32::UI::WindowsAndMessaging::{UpdateLayeredWindow, ULW_ALPHA};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::DwmSetWindowAttribute;
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateCompatibleDC, CreateDIBSection, CreatePen, DeleteDC, DeleteObject, EndPaint,
    GetStockObject, InvalidateRect, Rectangle, SelectObject, SetStretchBltMode,
    StretchBlt, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HALFTONE, HBITMAP, HDC,
    HOLLOW_BRUSH, PAINTSTRUCT, PS_SOLID, SRCCOPY,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, ReleaseCapture};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
    GetCursorPos, GetWindowLongPtrW, GetWindowRect, KillTimer, LoadCursorW, PostMessageW,
    RegisterClassW, SendMessageW, SetLayeredWindowAttributes, SetTimer, SetWindowLongPtrW,
    SetWindowPos, ShowWindow, TrackPopupMenu, CS_DBLCLKS, GWLP_USERDATA, HTCAPTION, IDC_SIZEALL,
    LWA_ALPHA, MF_SEPARATOR, MF_STRING, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOZORDER, SW_SHOW,
    TPM_LEFTALIGN, TPM_RETURNCMD, TPM_TOPALIGN, WM_DESTROY, WM_ERASEBKGND, WM_KEYDOWN,
    WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_MBUTTONUP, WM_MOUSEWHEEL, WM_NCLBUTTONDOWN, WM_NULL,
    WM_PAINT, WM_RBUTTONUP, WM_TIMER, WNDCLASSW, WS_EX_LAYERED, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_POPUP,
};

use crate::history;
use crate::win_util::{copy_bgra_to_clipboard, save_bgra_as_png_dialog, to_wide};

const PIN_CLASS: &str = "ScreenToSearchPinWindow";
const FLASH_TIMER_ID: usize = 1;

const MENU_COPY: u32 = 2001;
const MENU_SAVE: u32 = 2002;
const MENU_ALPHA_100: u32 = 2003;
const MENU_ALPHA_80: u32 = 2004;
const MENU_ALPHA_55: u32 = 2005;
const MENU_RESET: u32 = 2006;
const MENU_CLOSE: u32 = 2007;

struct PinState {
    hwnd: HWND,
    image: RawBgraImage,
    dib: HBITMAP,
    cutout: bool,
    opacity: u8,
    orig_w: i32,
    orig_h: i32,
    scale: f64,
    flash_green: bool,
}

impl PinState {
    fn new(image: RawBgraImage) -> Option<Self> {
        let orig_w = (image.width as i32).max(24);
        let orig_h = (image.height as i32).max(24);
        let cutout = image.data.chunks_exact(4).any(|px| px[3] != 255);
        let dib = create_pin_dib(&image)?;
        Some(Self {
            cutout,
            opacity: 255,
            hwnd: HWND::default(),
            image,
            dib,
            orig_w,
            orig_h,
            scale: 1.0,
            flash_green: false,
        })
    }

    fn copy_image(&mut self) {
        if copy_bgra_to_clipboard(self.hwnd, &self.image).is_ok() {
            history::push_image(self.image.clone());
            if self.cutout {
                return;
            }
            self.flash_green = true;
            unsafe {
                let _ = InvalidateRect(Some(self.hwnd), None, false);
                let _ = SetTimer(Some(self.hwnd), FLASH_TIMER_ID, 320, None);
            }
        }
    }

    fn save_image(&self) {
        let _ = save_bgra_as_png_dialog(self.hwnd, &self.image);
    }

    fn apply_scale(&mut self, new_scale: f64) {
        let scale = new_scale.clamp(0.25, 4.0);
        if self.cutout {
            let w = (self.image.width as f64 * scale).round().max(1.0) as u32;
            let h = (self.image.height as f64 * scale).round().max(1.0) as u32;
            // Limit the temporary buffers needed for large multi-monitor captures.
            if u64::from(w) * u64::from(h) > 64 * 1024 * 1024 {
                return;
            }
            let Some(mut dib) = create_pin_dib(&resize_bgra(&self.image, w, h)) else { return };
            if self.present_cutout(dib, w, h) {
                std::mem::swap(&mut self.dib, &mut dib);
                self.scale = scale;
            }
            unsafe { let _ = DeleteObject(dib.into()); }
            return;
        }
        self.scale = scale;
        let nw = ((self.orig_w as f64) * self.scale).round().max(48.0) as i32 + 4;
        let nh = ((self.orig_h as f64) * self.scale).round().max(32.0) as i32 + 4;
        unsafe {
            let _ = SetWindowPos(
                self.hwnd,
                None,
                0,
                0,
                nw,
                nh,
                SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }

    // Per-pixel layered windows must never use SetLayeredWindowAttributes.
    fn present_cutout(&self, dib: HBITMAP, w: u32, h: u32) -> bool {
        let size = SIZE { cx: w as i32, cy: h as i32 };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: self.opacity,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        unsafe {
            let dc = CreateCompatibleDC(None);
            if dc.is_invalid() {
                return false;
            }
            let old = SelectObject(dc, dib.into());
            let result = UpdateLayeredWindow(
                self.hwnd, None, None, Some(&size), Some(dc), Some(&POINT::default()),
                COLORREF(0), Some(&blend), ULW_ALPHA,
            );
            SelectObject(dc, old);
            let _ = DeleteDC(dc);
            result.is_ok()
        }
    }

    fn set_opacity(&mut self, alpha: u8) {
        if self.cutout {
            self.opacity = alpha;
            let w = (self.image.width as f64 * self.scale).round().max(1.0) as u32;
            let h = (self.image.height as f64 * self.scale).round().max(1.0) as u32;
            self.present_cutout(self.dib, w, h);
            return;
        }
        unsafe {
            let _ = SetLayeredWindowAttributes(self.hwnd, COLORREF(0), alpha, LWA_ALPHA);
        }
    }

    fn show_context_menu(&mut self) {
        unsafe {
            let Ok(menu) = CreatePopupMenu() else { return };
            let items: &[(u32, &str)] = &[
                (MENU_COPY, "Copy image (Ctrl+C)"),
                (MENU_SAVE, "Save PNG… (Ctrl+S)"),
                (0, ""),
                (MENU_ALPHA_100, "Opacity: 100%"),
                (MENU_ALPHA_80, "Opacity: 80%"),
                (MENU_ALPHA_55, "Opacity: 55%"),
                (MENU_RESET, "Reset size (100%)"),
                (0, ""),
                (MENU_CLOSE, "Close pin (Esc)"),
            ];
            for &(id, label) in items {
                if id == 0 {
                    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
                } else {
                    let w = to_wide(label);
                    let _ = AppendMenuW(menu, MF_STRING, id as usize, PCWSTR(w.as_ptr()));
                }
            }
            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let cmd = TrackPopupMenu(
                menu,
                TPM_LEFTALIGN | TPM_TOPALIGN | TPM_RETURNCMD,
                pt.x,
                pt.y,
                Some(0),
                self.hwnd,
                None,
            );
            let _ = PostMessageW(Some(self.hwnd), WM_NULL, WPARAM(0), LPARAM(0));
            let _ = DestroyMenu(menu);
            match cmd.0 as u32 {
                MENU_COPY => self.copy_image(),
                MENU_SAVE => self.save_image(),
                MENU_ALPHA_100 => self.set_opacity(255),
                MENU_ALPHA_80 => self.set_opacity(204),
                MENU_ALPHA_55 => self.set_opacity(140),
                MENU_RESET => self.apply_scale(1.0),
                MENU_CLOSE => {
                    let _ = DestroyWindow(self.hwnd);
                }
                _ => {}
            }
        }
    }

    fn paint(&self, hdc: HDC) {
        unsafe {
            let mut wr = RECT::default();
            if GetWindowRect(self.hwnd, &mut wr).is_err() {
                return;
            }
            let w = (wr.right - wr.left).max(4);
            let h = (wr.bottom - wr.top).max(4);

            let src_dc = CreateCompatibleDC(Some(hdc));
            let old_bmp = SelectObject(src_dc, self.dib.into());
            let _ = SetStretchBltMode(hdc, HALFTONE);
            let _ = StretchBlt(
                hdc,
                2,
                2,
                w - 4,
                h - 4,
                Some(src_dc),
                0,
                0,
                self.orig_w,
                self.orig_h,
                SRCCOPY,
            );
            SelectObject(src_dc, old_bmp);
            let _ = DeleteDC(src_dc);

            let border_color = if self.flash_green {
                0x0084_BA4E // green (BGR)
            } else {
                0x00E0_A46D // accent blue (BGR)
            };
            let pen = CreatePen(PS_SOLID, 2, COLORREF(border_color));
            let hollow = GetStockObject(HOLLOW_BRUSH);
            let op = SelectObject(hdc, pen.into());
            let ob = SelectObject(hdc, hollow);
            let _ = Rectangle(hdc, 1, 1, w - 1, h - 1);
            SelectObject(hdc, op);
            SelectObject(hdc, ob);
            let _ = DeleteObject(pen.into());
        }
    }
}

impl Drop for PinState {
    fn drop(&mut self) {
        unsafe {
            let _ = DeleteObject(self.dib.into());
        }
    }
}

pub fn create_pin_window(image: RawBgraImage, screen_x: i32, screen_y: i32) -> Option<HWND> {
    register_class();
    let w = (image.width as i32).max(24) + 4;
    let h = (image.height as i32).max(24) + 4;
    let state = Box::new(PinState::new(image)?);
    let inset = if state.cutout { 0 } else { 2 };
    let ptr = Box::into_raw(state);
    let class_w = to_wide(PIN_CLASS);
    let title_w = to_wide("Pinned Capture");

    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_LAYERED,
            PCWSTR(class_w.as_ptr()),
            PCWSTR(title_w.as_ptr()),
            WS_POPUP,
            screen_x - inset,
            screen_y - inset,
            w,
            h,
            None,
            None,
            GetModuleHandleW(None).ok().map(Into::into),
            Some(ptr as *const _),
        )
        .ok()?
    };
    if hwnd.is_invalid() {
        unsafe { drop(Box::from_raw(ptr)); }
        return None;
    }
    unsafe {
        let state = &*ptr;
        if state.cutout {
            if !state.present_cutout(state.dib, state.image.width, state.image.height) {
                let _ = DestroyWindow(hwnd);
                return None;
            }
            let _ = ShowWindow(hwnd, SW_SHOW);
            return Some(hwnd);
        }
        let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA);
        let rounded: i32 = 3; // DWMWCP_ROUNDSMALL
        let _ = DwmSetWindowAttribute(
            hwnd,
            windows::Win32::Graphics::Dwm::DWMWINDOWATTRIBUTE(33),
            &rounded as *const _ as *const _,
            4,
        );
        let _ = ShowWindow(hwnd, SW_SHOW);
    }
    Some(hwnd)
}

fn premultiply_row(src: &[u8], dst: &mut [u8]) {
    for (pixel, out) in src.chunks_exact(4).zip(dst.chunks_exact_mut(4)) {
        let alpha = pixel[3] as u16;
        for c in 0..3 {
            out[c] = ((pixel[c] as u16 * alpha + 127) / 255) as u8;
        }
        out[3] = pixel[3];
    }
}

fn create_pin_dib(img: &RawBgraImage) -> Option<HBITMAP> {
    let w = img.width as i32;
    let h = img.height as i32;
    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    unsafe {
        let mut bits: *mut std::ffi::c_void = ptr::null_mut();
        let hbmp = CreateDIBSection(None, &bmi, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
        let row_bytes = (w as usize) * 4;
        let dst_base = bits as *mut u8;
        for y in 0..(h as usize) {
            let src = &img.data[y * img.stride..y * img.stride + row_bytes];
            let dst = std::slice::from_raw_parts_mut(dst_base.add(y * row_bytes), row_bytes);
            premultiply_row(src, dst);
        }
        Some(hbmp)
    }
}

#[test]
fn cutout_preserves_transparency_and_premultiplies_edges() {
    let mut out = [0; 12];
    premultiply_row(&[140, 80, 255, 0, 140, 80, 255, 128, 140, 80, 255, 255], &mut out);
    assert_eq!(out, [0, 0, 0, 0, 70, 40, 128, 128, 140, 80, 255, 255]);
}

#[test]
fn hidden_layered_window_accepts_zoom_and_opacity() {
    let mut pin = PinState::new(RawBgraImage {
        width: 32,
        height: 24,
        stride: 128,
        data: [0, 0, 0, 0, 60, 80, 100, 255].repeat(16 * 24),
    }).unwrap();
    assert!(pin.cutout);
    register_class();
    unsafe {
        let class = to_wide(PIN_CLASS);
        pin.hwnd = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOOLWINDOW, PCWSTR(class.as_ptr()), PCWSTR::null(),
            WS_POPUP, 0, 0, 32, 24, None, None, GetModuleHandleW(None).ok().map(Into::into), None,
        ).unwrap();
        assert!(pin.present_cutout(pin.dib, 32, 24));
        pin.set_opacity(140);
        pin.apply_scale(2.0);
        let mut rect = RECT::default();
        GetWindowRect(pin.hwnd, &mut rect).unwrap();
        DestroyWindow(pin.hwnd).unwrap();
        assert_eq!((rect.right - rect.left, rect.bottom - rect.top), (64, 48));
        assert_eq!(pin.opacity, 140);
    }
}

fn register_class() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| unsafe {
        let class_w = to_wide(PIN_CLASS);
        let wc = WNDCLASSW {
            style: CS_DBLCLKS,
            lpfnWndProc: Some(pin_wnd_proc),
            hInstance: GetModuleHandleW(None).unwrap_or_default().into(),
            hCursor: LoadCursorW(None, IDC_SIZEALL).unwrap_or_default(),
            lpszClassName: PCWSTR(class_w.as_ptr()),
            ..Default::default()
        };
        let _ = RegisterClassW(&wc);
    });
}

unsafe extern "system" fn pin_wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if msg == windows::Win32::UI::WindowsAndMessaging::WM_NCCREATE {
        let cs = unsafe { &*(lparam.0 as *const windows::Win32::UI::WindowsAndMessaging::CREATESTRUCTW) };
        let ptr = cs.lpCreateParams as *mut PinState;
        if !ptr.is_null() {
            unsafe {
                (*ptr).hwnd = hwnd;
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, ptr as isize);
            }
        }
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }

    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut PinState };
    if ptr.is_null() {
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    let st = unsafe { &mut *ptr };

    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let hdc = unsafe { BeginPaint(hwnd, &mut ps) };
            if !st.cutout { st.paint(hdc); }
            unsafe { let _ = EndPaint(hwnd, &ps); }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            unsafe {
                let _ = ReleaseCapture();
                let _ = SendMessageW(hwnd, WM_NCLBUTTONDOWN, Some(WPARAM(HTCAPTION as usize)), Some(LPARAM(0)));
            }
            LRESULT(0)
        }
        WM_LBUTTONDBLCLK => {
            st.copy_image();
            LRESULT(0)
        }
        WM_RBUTTONUP => {
            st.show_context_menu();
            LRESULT(0)
        }
        WM_MBUTTONUP => {
            unsafe { let _ = DestroyWindow(hwnd); }
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam.0 >> 16) as u16) as i16;
            let factor = if delta > 0 { 1.12 } else { 1.0 / 1.12 };
            st.apply_scale(st.scale * factor);
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let vk = (wparam.0 & 0xFFFF) as u32;
            let ctrl = unsafe { (GetKeyState(0x11) as u16 & 0x8000) != 0 };
            match vk {
                0x1B => unsafe { let _ = DestroyWindow(hwnd); },
                0x43 if ctrl => st.copy_image(),
                0x53 if ctrl => st.save_image(),
                _ => {}
            }
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == FLASH_TIMER_ID => {
            unsafe { let _ = KillTimer(Some(hwnd), FLASH_TIMER_ID); }
            st.flash_green = false;
            unsafe { let _ = InvalidateRect(Some(hwnd), None, false); }
            LRESULT(0)
        }
        WM_DESTROY => {
            unsafe {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                drop(Box::from_raw(ptr));
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}
