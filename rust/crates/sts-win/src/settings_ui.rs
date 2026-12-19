use std::ptr;

use sts_core::models::{PointI, RectI};
use sts_core::settings::{AppSettings, ShortcutBinding, LANGUAGES, SEARCH_ENGINES};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::DwmSetWindowAttribute;
use windows::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, ClientToScreen, CreateCompatibleBitmap, CreateCompatibleDC,
    CreateDIBSection, CreateFontW, CreatePen, CreateSolidBrush, DeleteDC, DeleteObject, DrawTextW,
    Ellipse, EndPaint, FillRect, GetDC, GetMonitorInfoW, InvalidateRect, LineTo,
    MonitorFromPoint, MoveToEx, ReleaseDC, RoundRect, SelectObject, SetBkMode, SetTextColor,
    BITMAPINFO, BITMAPINFOHEADER, BI_RGB, CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DEFAULT_PITCH,
    DEFAULT_QUALITY, DIB_RGB_COLORS, DT_CENTER, DT_END_ELLIPSIS, DT_LEFT, DT_RIGHT, DT_SINGLELINE,
    DT_VCENTER, DT_WORDBREAK, FW_NORMAL, FW_SEMIBOLD, HBITMAP, HDC, HFONT, MONITORINFO,
    MONITOR_DEFAULTTOPRIMARY, OUT_DEFAULT_PRECIS, PAINTSTRUCT, PS_SOLID, SRCCOPY, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, GetDpiForWindow, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, GetCursorPos,
    GetWindowLongPtrW, LoadCursorW, LoadIconW, PostMessageW, RegisterClassW, SendMessageW,
    SetCursor, SetForegroundWindow, SetWindowLongPtrW, SetWindowPos, ShowWindow, TrackPopupMenu,
    CS_HREDRAW, CS_VREDRAW, GWLP_USERDATA, HTCAPTION, ICON_BIG, ICON_SMALL, IDC_ARROW, IDC_HAND,
    MF_CHECKED, MF_STRING, MF_UNCHECKED, SWP_NOACTIVATE, SWP_NOZORDER, SW_HIDE, SW_MINIMIZE,
    SW_RESTORE, SW_SHOW, TPM_LEFTALIGN, TPM_RETURNCMD, TPM_TOPALIGN, WM_ACTIVATE, WM_CLOSE,
    WM_DESTROY, WM_DPICHANGED, WM_ERASEBKGND, WM_KEYDOWN, WM_KEYUP, WM_LBUTTONDOWN, WM_LBUTTONUP,
    WM_MOUSEMOVE, WM_NCLBUTTONDOWN, WM_PAINT, WM_SETCURSOR, WM_SETICON, WM_SYSKEYDOWN,
    WM_SYSKEYUP, WNDCLASSW, WS_EX_APPWINDOW, WS_POPUP,
};

use crate::hooks;
use crate::win_util::{startup_is_enabled, startup_set_enabled, to_wide};

const SETTINGS_CLASS: &str = "ScreenToSearchRustSettings";
const LOGO_PNG: &[u8] = include_bytes!("../../../../assets/ScreenToSearch.png");

pub const WM_APP_SETTINGS_UPDATED: u32 = 0x8000 + 40;
pub const WM_APP_RECORDING_CHANGED: u32 = 0x8000 + 41;

// Logical dimensions at 96 DPI (100% scale).
const LOGICAL_W: i32 = 690;
const LOGICAL_H: i32 = 468;

#[inline]
const fn rgb(r: u8, g: u8, b: u8) -> u32 {
    (r as u32) | ((g as u32) << 8) | ((b as u32) << 16)
}

#[inline]
fn scale_px(logical: i32, dpi: u32) -> i32 {
    ((logical as f64 * dpi as f64) / 96.0).round() as i32
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HitZone {
    Minimize,
    Close,
    ShortcutRecord,
    ShortcutRemove,
    Slider,
    StartupToggle,
    SearchDrop,
    LangDrop,
    HwAccelToggle,
}

struct SettingsState {
    hwnd: HWND,
    host_hwnd: HWND,
    dpi: u32,
    settings: AppSettings,
    startup_enabled: bool,
    recording: bool,
    pending_shortcut: Option<ShortcutBinding>,
    status_msg: Option<String>,
    hover: Option<HitZone>,
    dragging_slider: bool,
    logo_dib: Option<(HBITMAP, i32, i32)>,
    f_title: HFONT,
    f_section: HFONT,
    f_label: HFONT,
    f_body: HFONT,
    f_small: HFONT,
}

impl SettingsState {
    fn new(host_hwnd: HWND, settings: AppSettings, dpi: u32) -> Self {
        let dpi = dpi.max(96);
        let logo_size = scale_px(32, dpi).max(16) as u32;
        let logo_dib = decode_logo_dib(logo_size);
        Self {
            hwnd: HWND::default(),
            host_hwnd,
            dpi,
            settings,
            startup_enabled: startup_is_enabled(),
            recording: false,
            pending_shortcut: None,
            status_msg: None,
            hover: None,
            dragging_slider: false,
            logo_dib,
            f_title: make_font(scale_px(24, dpi), FW_SEMIBOLD.0 as i32),
            f_section: make_font(scale_px(19, dpi), FW_SEMIBOLD.0 as i32),
            f_label: make_font(scale_px(13, dpi), FW_SEMIBOLD.0 as i32),
            f_body: make_font(scale_px(14, dpi), FW_NORMAL.0 as i32),
            f_small: make_font(scale_px(12, dpi), FW_NORMAL.0 as i32),
        }
    }

    #[inline]
    fn s(&self, v: i32) -> i32 {
        scale_px(v, self.dpi)
    }

    #[inline]
    fn sr(&self, x: i32, y: i32, w: i32, h: i32) -> RectI {
        RectI::new(self.s(x), self.s(y), self.s(w), self.s(h))
    }

    fn win_w(&self) -> i32 { self.s(LOGICAL_W) }
    fn win_h(&self) -> i32 { self.s(LOGICAL_H) }

    fn update_dpi(&mut self, new_dpi: u32) {
        let new_dpi = new_dpi.max(96);
        if new_dpi == self.dpi {
            return;
        }
        self.dpi = new_dpi;
        unsafe {
            if let Some((bmp, _, _)) = self.logo_dib.take() {
                let _ = DeleteObject(bmp.into());
            }
            let _ = DeleteObject(self.f_title.into());
            let _ = DeleteObject(self.f_section.into());
            let _ = DeleteObject(self.f_label.into());
            let _ = DeleteObject(self.f_body.into());
            let _ = DeleteObject(self.f_small.into());
        }
        self.logo_dib = decode_logo_dib(self.s(32).max(16) as u32);
        self.f_title = make_font(self.s(24), FW_SEMIBOLD.0 as i32);
        self.f_section = make_font(self.s(19), FW_SEMIBOLD.0 as i32);
        self.f_label = make_font(self.s(13), FW_SEMIBOLD.0 as i32);
        self.f_body = make_font(self.s(14), FW_NORMAL.0 as i32);
        self.f_small = make_font(self.s(12), FW_NORMAL.0 as i32);
    }

    fn rect_min(&self) -> RectI { self.sr(LOGICAL_W - 92, 0, 46, 44) }
    fn rect_close(&self) -> RectI { self.sr(LOGICAL_W - 46, 0, 46, 44) }
    fn rect_left_card(&self) -> RectI { self.sr(22, 58, 315, 388) }
    fn rect_right_card(&self) -> RectI { self.sr(353, 58, 315, 388) }
    fn rect_remove(&self) -> RectI { self.sr(245, 128, 72, 28) }
    fn rect_record(&self) -> RectI { self.sr(42, 164, 275, 40) }
    fn rect_slider(&self) -> RectI { self.sr(42, 268, 275, 28) }
    fn rect_toggle_row(&self) -> RectI { self.sr(42, 344, 275, 44) }
    fn rect_search_drop(&self) -> RectI { self.sr(373, 206, 275, 40) }
    fn rect_lang_drop(&self) -> RectI { self.sr(373, 286, 275, 40) }
    fn rect_hw_accel_row(&self) -> RectI { self.sr(373, 356, 275, 44) }

    fn hit_test(&self, pt: PointI) -> Option<HitZone> {
        if self.rect_close().contains_pt(pt.x, pt.y) { return Some(HitZone::Close); }
        if self.rect_min().contains_pt(pt.x, pt.y) { return Some(HitZone::Minimize); }
        if self.rect_remove().contains_pt(pt.x, pt.y) { return Some(HitZone::ShortcutRemove); }
        if self.rect_record().contains_pt(pt.x, pt.y) { return Some(HitZone::ShortcutRecord); }
        if self.rect_slider().contains_pt(pt.x, pt.y) { return Some(HitZone::Slider); }
        if self.rect_toggle_row().contains_pt(pt.x, pt.y) { return Some(HitZone::StartupToggle); }
        if self.rect_search_drop().contains_pt(pt.x, pt.y) { return Some(HitZone::SearchDrop); }
        if self.rect_lang_drop().contains_pt(pt.x, pt.y) { return Some(HitZone::LangDrop); }
        if self.rect_hw_accel_row().contains_pt(pt.x, pt.y) { return Some(HitZone::HwAccelToggle); }
        None
    }

    fn invalidate(&self) {
        unsafe { let _ = InvalidateRect(Some(self.hwnd), None, false); }
    }

    fn notify_settings_changed(&self) {
        self.settings.save();
        unsafe {
            let _ = PostMessageW(Some(self.host_hwnd), WM_APP_SETTINGS_UPDATED, WPARAM(0), LPARAM(0));
        }
    }

    fn start_recording(&mut self) {
        if self.recording { return; }
        self.recording = true;
        self.pending_shortcut = None;
        self.status_msg = Some("Press a key or key combination. Esc cancels.".into());
        unsafe {
            let _ = PostMessageW(Some(self.host_hwnd), WM_APP_RECORDING_CHANGED, WPARAM(1), LPARAM(0));
        }
        self.invalidate();
    }

    fn finish_recording(&mut self, chosen: Option<ShortcutBinding>) {
        if !self.recording { return; }
        self.recording = false;
        self.pending_shortcut = None;
        self.status_msg = None;
        if let Some(sc) = chosen {
            self.settings.shortcut = sc;
            self.notify_settings_changed();
        }
        unsafe {
            let _ = PostMessageW(Some(self.host_hwnd), WM_APP_RECORDING_CHANGED, WPARAM(0), LPARAM(0));
        }
        self.invalidate();
    }

    fn set_slider_from_x(&mut self, x: i32) {
        let r = self.rect_slider();
        let pad = self.s(10);
        let usable = (r.width - pad * 2).max(1);
        let ratio = ((x - (r.x + pad)) as f64 / usable as f64).clamp(0.0, 1.0);
        let raw = 200.0 + ratio * 800.0;
        let snapped = (200 + ((raw - 200.0) / 50.0).round() as i32 * 50).clamp(200, 1000);
        if snapped != self.settings.hold_milliseconds {
            self.settings.hold_milliseconds = snapped;
            self.notify_settings_changed();
            self.invalidate();
        }
    }

    fn show_dropdown(&mut self, zone: HitZone) {
        let (rect, items, current_code) = match zone {
            HitZone::SearchDrop => (self.rect_search_drop(), SEARCH_ENGINES, self.settings.search_engine.as_str()),
            HitZone::LangDrop => (self.rect_lang_drop(), LANGUAGES, self.settings.language.as_str()),
            _ => return,
        };
        unsafe {
            let Ok(menu) = CreatePopupMenu() else { return };
            for (idx, &(name, code)) in items.iter().enumerate() {
                let flags = MF_STRING | if code == current_code { MF_CHECKED } else { MF_UNCHECKED };
                let wide = to_wide(name);
                let _ = AppendMenuW(menu, flags, idx + 1, PCWSTR(wide.as_ptr()));
            }
            let mut pt = POINT { x: rect.left(), y: rect.bottom() + self.s(2) };
            let _ = ClientToScreen(self.hwnd, &mut pt);
            let _ = SetForegroundWindow(self.hwnd);
            let cmd = TrackPopupMenu(menu, TPM_LEFTALIGN | TPM_TOPALIGN | TPM_RETURNCMD, pt.x, pt.y, Some(0), self.hwnd, None);
            let _ = DestroyMenu(menu);
            let chosen = cmd.0 as usize;
            if chosen >= 1 && chosen <= items.len() {
                let code = items[chosen - 1].1.to_string();
                if zone == HitZone::SearchDrop {
                    self.settings.search_engine = code;
                } else {
                    self.settings.language = code;
                }
                self.notify_settings_changed();
                self.invalidate();
            }
        }
    }

    fn paint(&self, hdc: HDC) {
        let win_w = self.win_w();
        let win_h = self.win_h();
        unsafe {
            let mem = CreateCompatibleDC(Some(hdc));
            let bmp = CreateCompatibleBitmap(hdc, win_w, win_h);
            let old_bmp = SelectObject(mem, bmp.into());

            // Window background
            let full = RECT { left: 0, top: 0, right: win_w, bottom: win_h };
            let bg = CreateSolidBrush(COLORREF(rgb(11, 14, 19)));
            let _ = FillRect(mem, &full, bg);
            let _ = DeleteObject(bg.into());

            let _ = SetBkMode(mem, TRANSPARENT);

            // Title bar text & caption buttons
            draw_text(mem, "Settings", self.sr(28, 6, 220, 34), self.f_title, rgb(242, 246, 252), DT_LEFT | DT_VCENTER | DT_SINGLELINE);
            self.draw_caption_btn(mem, self.rect_min(), false, self.hover == Some(HitZone::Minimize));
            self.draw_caption_btn(mem, self.rect_close(), true, self.hover == Some(HitZone::Close));

            // Two rounded cards
            draw_round_box(mem, self.rect_left_card(), self.s(14), rgb(21, 27, 35), rgb(40, 51, 65));
            draw_round_box(mem, self.rect_right_card(), self.s(14), rgb(21, 27, 35), rgb(40, 51, 65));

            // Left Card: Activation
            draw_text(mem, "Activation", self.sr(42, 78, 200, 28), self.f_section, rgb(242, 246, 252), DT_LEFT | DT_VCENTER | DT_SINGLELINE);
            if let Some((logo_bmp, lw, lh)) = self.logo_dib {
                let ldc = CreateCompatibleDC(Some(mem));
                let ol = SelectObject(ldc, logo_bmp.into());
                let _ = BitBlt(mem, self.s(285), self.s(76), lw, lh, Some(ldc), 0, 0, SRCCOPY);
                SelectObject(ldc, ol);
                let _ = DeleteDC(ldc);
            }

            draw_text(mem, "Shortcut key", self.sr(42, 132, 160, 22), self.f_label, rgb(198, 210, 226), DT_LEFT | DT_VCENTER | DT_SINGLELINE);
            let remove_enabled = !self.recording && self.settings.shortcut.is_enabled();
            let remove_bg = if !remove_enabled { rgb(24, 30, 39) } else if self.hover == Some(HitZone::ShortcutRemove) { rgb(34, 46, 60) } else { rgb(27, 34, 44) };
            let remove_border = if remove_enabled && self.hover == Some(HitZone::ShortcutRemove) { rgb(102, 135, 183) } else { rgb(53, 65, 81) };
            draw_round_box(mem, self.rect_remove(), self.s(9), remove_bg, remove_border);
            draw_text(mem, "Remove", self.rect_remove(), self.f_small, if remove_enabled { rgb(242, 246, 252) } else { rgb(115, 126, 140) }, DT_CENTER | DT_VCENTER | DT_SINGLELINE);

            let rec_label = if self.recording {
                self.pending_shortcut.map(|s| s.display_name()).unwrap_or_else(|| "Press shortcut…".into())
            } else if self.settings.shortcut.is_enabled() {
                self.settings.shortcut.display_name()
            } else {
                "Set shortcut".into()
            };
            let rec_bg = if self.hover == Some(HitZone::ShortcutRecord) || self.recording { rgb(34, 46, 60) } else { rgb(27, 34, 44) };
            let rec_border = if self.recording { rgb(135, 174, 238) } else if self.hover == Some(HitZone::ShortcutRecord) { rgb(102, 135, 183) } else { rgb(53, 65, 81) };
            draw_round_box(mem, self.rect_record(), self.s(9), rec_bg, rec_border);
            draw_text(mem, &rec_label, self.rect_record().inflate(-self.s(8), 0), self.f_label, rgb(242, 246, 252), DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);

            if let Some(msg) = &self.status_msg {
                draw_text(mem, msg, self.sr(42, 208, 275, 28), self.f_small, rgb(146, 157, 173), DT_LEFT | DT_WORDBREAK);
            }

            // Hold duration + Slider
            draw_text(mem, "Hold duration", self.sr(42, 244, 170, 20), self.f_label, rgb(198, 210, 226), DT_LEFT | DT_VCENTER | DT_SINGLELINE);
            let ms_text = format!("{} ms", self.settings.hold_milliseconds);
            draw_text(mem, &ms_text, self.sr(220, 244, 97, 20), self.f_small, rgb(156, 195, 255), DT_RIGHT | DT_VCENTER | DT_SINGLELINE);
            self.draw_slider(mem, self.rect_slider());

            // Left Divider
            let div = RECT { left: self.s(42), top: self.s(322), right: self.s(317), bottom: self.s(322) + 1.max(self.s(1)) };
            let div_br = CreateSolidBrush(COLORREF(rgb(44, 57, 73)));
            let _ = FillRect(mem, &div, div_br);

            // Launch at sign-in toggle
            self.draw_toggle(mem, self.sr(42, 353, 43, 25), self.startup_enabled);
            draw_text(mem, "Launch at sign-in", self.sr(98, 346, 220, 20), self.f_label, rgb(198, 210, 226), DT_LEFT | DT_VCENTER | DT_SINGLELINE);
            draw_text(mem, "Keep the app ready in the tray", self.sr(98, 367, 220, 18), self.f_small, rgb(146, 157, 173), DT_LEFT | DT_VCENTER | DT_SINGLELINE);

            // Right Card: Text and search
            draw_text(mem, "Text and search", self.sr(373, 78, 260, 28), self.f_section, rgb(242, 246, 252), DT_LEFT | DT_VCENTER | DT_SINGLELINE);
            draw_text(mem, "Read text with", self.sr(373, 122, 260, 20), self.f_label, rgb(198, 210, 226), DT_LEFT | DT_VCENTER | DT_SINGLELINE);
            draw_text(mem, "Automatic multilingual OCR (PP-OCRv6)", self.sr(373, 146, 275, 20), self.f_small, rgb(146, 157, 173), DT_LEFT | DT_VCENTER | DT_SINGLELINE);

            draw_text(mem, "Search with", self.sr(373, 180, 260, 20), self.f_label, rgb(198, 210, 226), DT_LEFT | DT_VCENTER | DT_SINGLELINE);
            let search_name = SEARCH_ENGINES.iter().find(|x| x.1 == self.settings.search_engine).map_or("Google", |x| x.0);
            self.draw_dropdown(mem, self.rect_search_drop(), search_name, self.hover == Some(HitZone::SearchDrop));

            draw_text(mem, "Translate to", self.sr(373, 260, 260, 20), self.f_label, rgb(198, 210, 226), DT_LEFT | DT_VCENTER | DT_SINGLELINE);
            let lang_name = LANGUAGES.iter().find(|x| x.1 == self.settings.language).map_or("English", |x| x.0);
            self.draw_dropdown(mem, self.rect_lang_drop(), lang_name, self.hover == Some(HitZone::LangDrop));

            // Right Divider + Hardware Acceleration toggle
            let rdiv = RECT { left: self.s(373), top: self.s(340), right: self.s(648), bottom: self.s(340) + 1.max(self.s(1)) };
            let _ = FillRect(mem, &rdiv, div_br);
            let _ = DeleteObject(div_br.into());

            self.draw_toggle(mem, self.sr(373, 365, 43, 25), self.settings.hardware_acceleration);
            draw_text(mem, "GPU acceleration", self.sr(429, 358, 220, 20), self.f_label, rgb(198, 210, 226), DT_LEFT | DT_VCENTER | DT_SINGLELINE);
            draw_text(mem, "Use DirectML when supported", self.sr(429, 379, 220, 18), self.f_small, rgb(146, 157, 173), DT_LEFT | DT_VCENTER | DT_SINGLELINE);

            // Window outer border
            let pen = CreatePen(PS_SOLID, 1, COLORREF(rgb(40, 51, 65)));
            let hollow = windows::Win32::Graphics::Gdi::GetStockObject(windows::Win32::Graphics::Gdi::HOLLOW_BRUSH);
            let op = SelectObject(mem, pen.into());
            let ob = SelectObject(mem, hollow);
            let _ = windows::Win32::Graphics::Gdi::Rectangle(mem, 0, 0, win_w, win_h);
            SelectObject(mem, op);
            SelectObject(mem, ob);
            let _ = DeleteObject(pen.into());

            let _ = BitBlt(hdc, 0, 0, win_w, win_h, Some(mem), 0, 0, SRCCOPY);
            SelectObject(mem, old_bmp);
            let _ = DeleteObject(bmp.into());
            let _ = DeleteDC(mem);
        }
    }

    fn draw_caption_btn(&self, hdc: HDC, r: RectI, is_close: bool, hovered: bool) {
        unsafe {
            let color = if is_close && hovered {
                rgb(183, 46, 50)
            } else if hovered {
                rgb(36, 43, 53)
            } else {
                rgb(11, 14, 19)
            };
            let br = CreateSolidBrush(COLORREF(color));
            let wr = RECT { left: r.left(), top: r.top(), right: r.right(), bottom: r.bottom() };
            let _ = FillRect(hdc, &wr, br);
            let _ = DeleteObject(br.into());
            let pen = CreatePen(PS_SOLID, self.s(1).max(1), COLORREF(rgb(242, 246, 252)));
            let op = SelectObject(hdc, pen.into());
            let cx = r.x + r.width / 2;
            let cy = r.y + r.height / 2;
            let d = self.s(5).max(4);
            if is_close {
                let _ = MoveToEx(hdc, cx - d, cy - d, None);
                let _ = LineTo(hdc, cx + d + 1, cy + d + 1);
                let _ = MoveToEx(hdc, cx + d, cy - d, None);
                let _ = LineTo(hdc, cx - d - 1, cy + d + 1);
            } else {
                let _ = MoveToEx(hdc, cx - d, cy, None);
                let _ = LineTo(hdc, cx + d + 1, cy);
            }
            SelectObject(hdc, op);
            let _ = DeleteObject(pen.into());
        }
    }

    fn draw_slider(&self, hdc: HDC, r: RectI) {
        unsafe {
            let pad = self.s(10);
            let cy = r.y + r.height / 2;
            let track_h = self.s(4).max(3);
            let track_w = (r.width - pad * 2).max(1);
            let ratio = ((self.settings.hold_milliseconds - 200) as f64 / 800.0).clamp(0.0, 1.0);
            let thumb_x = r.x + pad + (ratio * track_w as f64).round() as i32;
            let thumb_r = self.s(9).max(6);

            draw_round_box(hdc, RectI::new(r.x + pad, cy - track_h / 2, track_w, track_h), track_h / 2, rgb(54, 66, 82), rgb(54, 66, 82));
            if thumb_x > r.x + pad + self.s(4) {
                draw_round_box(hdc, RectI::new(r.x + pad, cy - track_h / 2, thumb_x - (r.x + pad), track_h), track_h / 2, rgb(109, 164, 245), rgb(109, 164, 245));
            }
            let tb = CreateSolidBrush(COLORREF(rgb(236, 244, 255)));
            let tp = CreatePen(PS_SOLID, self.s(2).max(1), COLORREF(rgb(141, 185, 252)));
            let ob = SelectObject(hdc, tb.into());
            let op = SelectObject(hdc, tp.into());
            let _ = Ellipse(hdc, thumb_x - thumb_r, cy - thumb_r, thumb_x + thumb_r, cy + thumb_r);
            SelectObject(hdc, ob);
            SelectObject(hdc, op);
            let _ = DeleteObject(tb.into());
            let _ = DeleteObject(tp.into());
        }
    }

    fn draw_toggle(&self, hdc: HDC, r: RectI, checked: bool) {
        unsafe {
            let track = if checked { rgb(77, 130, 213) } else { rgb(57, 68, 83) };
            draw_round_box(hdc, r, r.height / 2, track, track);
            let inset = self.s(3).max(2);
            let knob = (r.height - inset * 2).max(8);
            let tx = if checked { r.right() - inset - knob } else { r.left() + inset };
            let thumb = CreateSolidBrush(COLORREF(if checked { rgb(255, 255, 255) } else { rgb(220, 229, 242) }));
            let pen = CreatePen(PS_SOLID, 1, COLORREF(track));
            let ob = SelectObject(hdc, thumb.into());
            let op = SelectObject(hdc, pen.into());
            let _ = Ellipse(hdc, tx, r.top() + inset, tx + knob, r.top() + inset + knob);
            SelectObject(hdc, ob);
            SelectObject(hdc, op);
            let _ = DeleteObject(thumb.into());
            let _ = DeleteObject(pen.into());
        }
    }

    fn draw_dropdown(&self, hdc: HDC, r: RectI, text: &str, hovered: bool) {
        unsafe {
            let fill = if hovered { rgb(34, 46, 60) } else { rgb(27, 34, 44) };
            let border = if hovered { rgb(102, 135, 183) } else { rgb(53, 65, 81) };
            draw_round_box(hdc, r, self.s(9), fill, border);
            let sep = CreatePen(PS_SOLID, 1, COLORREF(rgb(48, 59, 73)));
            let op = SelectObject(hdc, sep.into());
            let _ = MoveToEx(hdc, r.right() - self.s(35), r.top() + self.s(8), None);
            let _ = LineTo(hdc, r.right() - self.s(35), r.bottom() - self.s(8));
            SelectObject(hdc, op);
            let _ = DeleteObject(sep.into());

            let chev = CreatePen(PS_SOLID, self.s(2).max(1), COLORREF(rgb(168, 182, 201)));
            let op2 = SelectObject(hdc, chev.into());
            let cx = r.right() - self.s(18);
            let cy = r.top() + r.height / 2;
            let dx = self.s(4).max(3);
            let dy = self.s(2).max(2);
            let _ = MoveToEx(hdc, cx - dx, cy - dy, None);
            let _ = LineTo(hdc, cx, cy + dy);
            let _ = LineTo(hdc, cx + dx, cy - dy);
            SelectObject(hdc, op2);
            let _ = DeleteObject(chev.into());

            draw_text(
                hdc,
                text,
                RectI::new(r.left() + self.s(12), r.top(), r.width - self.s(50), r.height),
                self.f_body,
                rgb(242, 246, 252),
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
            );
        }
    }
}

impl Drop for SettingsState {
    fn drop(&mut self) {
        unsafe {
            if let Some((bmp, _, _)) = self.logo_dib {
                let _ = DeleteObject(bmp.into());
            }
            let _ = DeleteObject(self.f_title.into());
            let _ = DeleteObject(self.f_section.into());
            let _ = DeleteObject(self.f_label.into());
            let _ = DeleteObject(self.f_body.into());
            let _ = DeleteObject(self.f_small.into());
        }
    }
}

fn active_monitor_dpi_and_work_area() -> (u32, RECT) {
    unsafe {
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let hmon = MonitorFromPoint(pt, MONITOR_DEFAULTTOPRIMARY);
        let mut dpi_x = 96u32;
        let mut dpi_y = 96u32;
        if GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y).is_err() {
            dpi_x = 96;
        }
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let work = if GetMonitorInfoW(hmon, &mut mi).as_bool() {
            mi.rcWork
        } else {
            RECT { left: 0, top: 0, right: 1920, bottom: 1080 }
        };
        (dpi_x.max(96), work)
    }
}

pub fn create_settings_window(host_hwnd: HWND, settings: AppSettings) -> HWND {
    register_class();
    let (dpi, work) = active_monitor_dpi_and_work_area();
    let win_w = scale_px(LOGICAL_W, dpi);
    let win_h = scale_px(LOGICAL_H, dpi);
    let x = work.left + ((work.right - work.left - win_w) / 2).max(0);
    let y = work.top + ((work.bottom - work.top - win_h) / 2).max(0);

    let state = Box::new(SettingsState::new(host_hwnd, settings, dpi));
    let ptr = Box::into_raw(state);
    let class_w = to_wide(SETTINGS_CLASS);
    let title_w = to_wide("Settings");

    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_APPWINDOW,
            PCWSTR(class_w.as_ptr()),
            PCWSTR(title_w.as_ptr()),
            WS_POPUP,
            x,
            y,
            win_w,
            win_h,
            None,
            None,
            GetModuleHandleW(None).ok().map(Into::into),
            Some(ptr as *const _),
        )
        .unwrap_or_default()
    };
    if !hwnd.is_invalid() {
        unsafe {
            let actual_dpi = GetDpiForWindow(hwnd);
            if actual_dpi >= 96 && actual_dpi != dpi {
                let st = &mut *ptr;
                st.update_dpi(actual_dpi);
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    x,
                    y,
                    st.win_w(),
                    st.win_h(),
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
            let dark: i32 = 1;
            let _ = DwmSetWindowAttribute(hwnd, windows::Win32::Graphics::Dwm::DWMWINDOWATTRIBUTE(20), &dark as *const _ as *const _, 4);
            let rounded: i32 = 2;
            let _ = DwmSetWindowAttribute(hwnd, windows::Win32::Graphics::Dwm::DWMWINDOWATTRIBUTE(33), &rounded as *const _ as *const _, 4);
            if let Ok(hmod) = GetModuleHandleW(None) {
                if let Ok(hicon) = LoadIconW(Some(hmod.into()), PCWSTR(1 as *const u16)) {
                    let _ = SendMessageW(hwnd, WM_SETICON, Some(WPARAM(ICON_BIG as usize)), Some(LPARAM(hicon.0 as isize)));
                    let _ = SendMessageW(hwnd, WM_SETICON, Some(WPARAM(ICON_SMALL as usize)), Some(LPARAM(hicon.0 as isize)));
                }
            }
        }
    }
    hwnd
}

pub fn show_settings_window(hwnd: HWND) {
    unsafe {
        let _ = ShowWindow(hwnd, SW_RESTORE);
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
    }
}

pub fn hide_settings_window(hwnd: HWND) {
    unsafe { let _ = ShowWindow(hwnd, SW_HIDE); }
}

pub fn read_settings_from_window(hwnd: HWND) -> Option<AppSettings> {
    if hwnd.is_invalid() { return None; }
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const SettingsState };
    if ptr.is_null() { None } else { Some(unsafe { (*ptr).settings.clone() }) }
}

fn register_class() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| unsafe {
        let class_w = to_wide(SETTINGS_CLASS);
        let hmod = GetModuleHandleW(None).unwrap_or_default();
        let wc = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(settings_wnd_proc),
            hInstance: hmod.into(),
            hIcon: LoadIconW(Some(hmod.into()), PCWSTR(1 as *const u16)).unwrap_or_default(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: PCWSTR(class_w.as_ptr()),
            ..Default::default()
        };
        let _ = RegisterClassW(&wc);
    });
}

unsafe extern "system" fn settings_wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if msg == windows::Win32::UI::WindowsAndMessaging::WM_NCCREATE {
        let cs = unsafe { &*(lparam.0 as *const windows::Win32::UI::WindowsAndMessaging::CREATESTRUCTW) };
        let ptr = cs.lpCreateParams as *mut SettingsState;
        if !ptr.is_null() {
            unsafe {
                (*ptr).hwnd = hwnd;
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, ptr as isize);
            }
        }
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }

    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut SettingsState };
    if ptr.is_null() {
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    let st = unsafe { &mut *ptr };

    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_DPICHANGED => {
            let new_dpi = (wparam.0 & 0xFFFF) as u32;
            st.update_dpi(new_dpi);
            if lparam.0 != 0 {
                let suggested = unsafe { &*(lparam.0 as *const RECT) };
                unsafe {
                    let _ = SetWindowPos(
                        hwnd,
                        None,
                        suggested.left,
                        suggested.top,
                        st.win_w(),
                        st.win_h(),
                        SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                }
            }
            st.invalidate();
            LRESULT(0)
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let hdc = unsafe { BeginPaint(hwnd, &mut ps) };
            st.paint(hdc);
            unsafe { let _ = EndPaint(hwnd, &ps); }
            LRESULT(0)
        }
        WM_SETCURSOR => {
            let id = if st.hover.is_some() { IDC_HAND } else { IDC_ARROW };
            unsafe {
                if let Ok(c) = LoadCursorW(None, id) {
                    let _ = SetCursor(Some(c));
                }
            }
            LRESULT(1)
        }
        WM_MOUSEMOVE => {
            let pt = PointI::new((lparam.0 & 0xFFFF) as i16 as i32, ((lparam.0 >> 16) & 0xFFFF) as i16 as i32);
            if st.dragging_slider {
                st.set_slider_from_x(pt.x);
                return LRESULT(0);
            }
            let hz = st.hit_test(pt);
            if hz != st.hover {
                st.hover = hz;
                st.invalidate();
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let pt = PointI::new((lparam.0 & 0xFFFF) as i16 as i32, ((lparam.0 >> 16) & 0xFFFF) as i16 as i32);
            match st.hit_test(pt) {
                Some(HitZone::Close) => hide_settings_window(hwnd),
                Some(HitZone::Minimize) => unsafe { let _ = ShowWindow(hwnd, SW_MINIMIZE); },
                Some(HitZone::ShortcutRecord) => st.start_recording(),
                Some(HitZone::ShortcutRemove) if !st.recording && st.settings.shortcut.is_enabled() => {
                    st.settings.shortcut = ShortcutBinding::DISABLED;
                    st.status_msg = None;
                    st.notify_settings_changed();
                    st.invalidate();
                }
                Some(HitZone::Slider) => {
                    st.dragging_slider = true;
                    unsafe { let _ = SetCapture(hwnd); }
                    st.set_slider_from_x(pt.x);
                }
                Some(HitZone::StartupToggle) => {
                    let next = !st.startup_enabled;
                    match startup_set_enabled(next) {
                        Ok(()) => {
                            st.startup_enabled = next;
                            st.settings.launch_at_sign_in = next;
                            st.status_msg = None;
                            st.notify_settings_changed();
                        }
                        Err(e) => {
                            st.status_msg = Some(format!("Could not update sign-in setting: {e}"));
                        }
                    }
                    st.invalidate();
                }
                Some(HitZone::HwAccelToggle) => {
                    st.settings.hardware_acceleration = !st.settings.hardware_acceleration;
                    st.notify_settings_changed();
                    st.invalidate();
                }
                Some(z @ (HitZone::SearchDrop | HitZone::LangDrop)) => st.show_dropdown(z),
                _ if pt.y < st.s(44) => unsafe {
                    let _ = ReleaseCapture();
                    let _ = SendMessageW(hwnd, WM_NCLBUTTONDOWN, Some(WPARAM(HTCAPTION as usize)), Some(LPARAM(0)));
                },
                _ => {}
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            if st.dragging_slider {
                st.dragging_slider = false;
                unsafe { let _ = ReleaseCapture(); }
            }
            LRESULT(0)
        }
        WM_KEYDOWN | WM_SYSKEYDOWN if st.recording => {
            let vk = (wparam.0 & 0xFFFF) as u32;
            if vk == 0x1B {
                st.finish_recording(None);
                return LRESULT(0);
            }
            let sc = ShortcutBinding { key: vk, modifiers: hooks::current_modifiers() };
            if sc.is_enabled() && sc.is_valid() {
                st.pending_shortcut = Some(sc);
                st.status_msg = Some("Release the key to save this shortcut.".into());
                st.invalidate();
            }
            LRESULT(0)
        }
        WM_KEYDOWN if !st.recording && (wparam.0 & 0xFFFF) == 0x1B => {
            hide_settings_window(hwnd);
            LRESULT(0)
        }
        WM_KEYUP | WM_SYSKEYUP if st.recording => {
            let vk = (wparam.0 & 0xFFFF) as u32;
            if let Some(sc) = st.pending_shortcut {
                if sc.key == vk {
                    st.finish_recording(Some(sc));
                }
            }
            LRESULT(0)
        }
        WM_ACTIVATE => {
            if (wparam.0 & 0xFFFF) == 0 {
                st.finish_recording(None);
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            st.finish_recording(None);
            hide_settings_window(hwnd);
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

fn draw_round_box(hdc: HDC, r: RectI, radius: i32, fill_rgb: u32, border_rgb: u32) {
    unsafe {
        let br = CreateSolidBrush(COLORREF(fill_rgb));
        let pen = CreatePen(PS_SOLID, 1, COLORREF(border_rgb));
        let ob = SelectObject(hdc, br.into());
        let op = SelectObject(hdc, pen.into());
        let _ = RoundRect(hdc, r.left(), r.top(), r.right(), r.bottom(), radius * 2, radius * 2);
        SelectObject(hdc, ob);
        SelectObject(hdc, op);
        let _ = DeleteObject(br.into());
        let _ = DeleteObject(pen.into());
    }
}

fn draw_text(hdc: HDC, text: &str, r: RectI, font: HFONT, color: u32, flags: windows::Win32::Graphics::Gdi::DRAW_TEXT_FORMAT) {
    unsafe {
        let of = SelectObject(hdc, font.into());
        let _ = SetTextColor(hdc, COLORREF(color));
        let mut wr = RECT { left: r.left(), top: r.top(), right: r.right(), bottom: r.bottom() };
        let mut wide = to_wide(text);
        if wide.len() > 1 {
            let wlen = wide.len() - 1;
            let _ = DrawTextW(hdc, &mut wide[..wlen], &mut wr, flags);
        }
        SelectObject(hdc, of);
    }
}

fn make_font(height: i32, weight: i32) -> HFONT {
    let face = to_wide("Segoe UI");
    unsafe {
        CreateFontW(
            -height, 0, 0, 0, weight, 0, 0, 0,
            DEFAULT_CHARSET, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, DEFAULT_QUALITY,
            DEFAULT_PITCH.0 as u32, PCWSTR(face.as_ptr()),
        )
    }
}

fn decode_logo_dib(size: u32) -> Option<(HBITMAP, i32, i32)> {
    let dyn_img = image::load_from_memory(LOGO_PNG).ok()?;
    let resized = dyn_img.resize_exact(size, size, image::imageops::FilterType::Lanczos3);
    let rgba = resized.to_rgba8();
    let (w, h) = rgba.dimensions();
    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w as i32,
            biHeight: -(h as i32),
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    unsafe {
        let dc = GetDC(None);
        let mut bits: *mut std::ffi::c_void = ptr::null_mut();
        let hbmp = CreateDIBSection(Some(dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
        let dst = std::slice::from_raw_parts_mut(bits as *mut u8, (w * h * 4) as usize);
        let src = rgba.as_raw();
        for i in (0..src.len()).step_by(4) {
            // Premultiply onto card background #151B23 (21, 27, 35)
            let a = src[i + 3] as u32;
            let inv = 255 - a;
            dst[i] = ((src[i + 2] as u32 * a + 35 * inv) / 255) as u8;
            dst[i + 1] = ((src[i + 1] as u32 * a + 27 * inv) / 255) as u8;
            dst[i + 2] = ((src[i] as u32 * a + 21 * inv) / 255) as u8;
            dst[i + 3] = 255;
        }
        ReleaseDC(None, dc);
        Some((hbmp, w as i32, h as i32))
    }
}
