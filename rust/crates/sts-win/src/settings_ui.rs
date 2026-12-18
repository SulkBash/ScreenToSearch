use std::ptr;

use sts_core::models::{PointI, RectI};
use sts_core::settings::{AppSettings, ShortcutBinding, LANGUAGES, SEARCH_ENGINES};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::DwmSetWindowAttribute;
use windows::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, ClientToScreen, CreateCompatibleBitmap, CreateCompatibleDC,
    CreateDIBSection, CreateFontW, CreatePen, CreateSolidBrush, DeleteDC, DeleteObject, DrawTextW,
    Ellipse, EndPaint, FillRect, GetDC, InvalidateRect, LineTo, MoveToEx, ReleaseDC, RoundRect,
    SelectObject, SetBkMode, SetTextColor, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
    CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DEFAULT_PITCH, DEFAULT_QUALITY, DIB_RGB_COLORS,
    DT_CENTER, DT_END_ELLIPSIS, DT_LEFT, DT_RIGHT, DT_SINGLELINE, DT_VCENTER, DT_WORDBREAK,
    FW_NORMAL, FW_SEMIBOLD, HBITMAP, HDC, HFONT, OUT_DEFAULT_PRECIS, PAINTSTRUCT,
    PS_SOLID, SRCCOPY, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, GetSystemMetrics,
    GetWindowLongPtrW, LoadCursorW, LoadIconW, PostMessageW, RegisterClassW, SendMessageW,
    SetCursor, SetForegroundWindow, SetWindowLongPtrW, ShowWindow, TrackPopupMenu, CS_HREDRAW,
    CS_VREDRAW, GWLP_USERDATA, HTCAPTION, ICON_BIG, ICON_SMALL, IDC_ARROW, IDC_HAND, MF_CHECKED,
    MF_STRING, MF_UNCHECKED, SM_CXSCREEN, SM_CYSCREEN, SW_HIDE, SW_MINIMIZE, SW_RESTORE, SW_SHOW,
    TPM_LEFTALIGN, TPM_RETURNCMD, TPM_TOPALIGN, WM_ACTIVATE, WM_CLOSE, WM_DESTROY, WM_ERASEBKGND,
    WM_KEYDOWN, WM_KEYUP, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_NCLBUTTONDOWN, WM_PAINT,
    WM_SETCURSOR, WM_SETICON, WM_SYSKEYDOWN, WM_SYSKEYUP, WNDCLASSW, WS_EX_APPWINDOW, WS_POPUP,
};

use crate::hooks;
use crate::win_util::{startup_is_enabled, startup_set_enabled, to_wide};

const SETTINGS_CLASS: &str = "ScreenToSearchRustSettings";
const LOGO_PNG: &[u8] = include_bytes!("../../../../src/ScreenToSearch/Assets/ScreenToSearch.png");

pub const WM_APP_SETTINGS_UPDATED: u32 = 0x8000 + 40;
pub const WM_APP_RECORDING_CHANGED: u32 = 0x8000 + 41;

const WIN_W: i32 = 690;
const WIN_H: i32 = 440;

#[inline]
const fn rgb(r: u8, g: u8, b: u8) -> u32 {
    (r as u32) | ((g as u32) << 8) | ((b as u32) << 16)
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
}

struct SettingsState {
    hwnd: HWND,
    host_hwnd: HWND,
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
    fn new(host_hwnd: HWND, settings: AppSettings) -> Self {
        let logo_dib = decode_logo_dib();
        Self {
            hwnd: HWND::default(),
            host_hwnd,
            settings,
            startup_enabled: startup_is_enabled(),
            recording: false,
            pending_shortcut: None,
            status_msg: None,
            hover: None,
            dragging_slider: false,
            logo_dib,
            f_title: make_font(24, FW_SEMIBOLD.0 as i32),
            f_section: make_font(19, FW_SEMIBOLD.0 as i32),
            f_label: make_font(13, FW_SEMIBOLD.0 as i32),
            f_body: make_font(14, FW_NORMAL.0 as i32),
            f_small: make_font(12, FW_NORMAL.0 as i32),
        }
    }

    fn rect_min() -> RectI { RectI::new(WIN_W - 92, 0, 46, 44) }
    fn rect_close() -> RectI { RectI::new(WIN_W - 46, 0, 46, 44) }
    fn rect_left_card() -> RectI { RectI::new(22, 58, 315, 360) }
    fn rect_right_card() -> RectI { RectI::new(353, 58, 315, 360) }
    fn rect_remove() -> RectI { RectI::new(245, 128, 72, 28) }
    fn rect_record() -> RectI { RectI::new(42, 164, 275, 40) }
    fn rect_slider() -> RectI { RectI::new(42, 268, 275, 28) }
    fn rect_toggle_row() -> RectI { RectI::new(42, 336, 275, 44) }
    fn rect_search_drop() -> RectI { RectI::new(373, 212, 275, 40) }
    fn rect_lang_drop() -> RectI { RectI::new(373, 294, 275, 40) }

    fn hit_test(&self, pt: PointI) -> Option<HitZone> {
        if Self::rect_close().contains_pt(pt.x, pt.y) { return Some(HitZone::Close); }
        if Self::rect_min().contains_pt(pt.x, pt.y) { return Some(HitZone::Minimize); }
        if Self::rect_remove().contains_pt(pt.x, pt.y) { return Some(HitZone::ShortcutRemove); }
        if Self::rect_record().contains_pt(pt.x, pt.y) { return Some(HitZone::ShortcutRecord); }
        if Self::rect_slider().contains_pt(pt.x, pt.y) { return Some(HitZone::Slider); }
        if Self::rect_toggle_row().contains_pt(pt.x, pt.y) { return Some(HitZone::StartupToggle); }
        if Self::rect_search_drop().contains_pt(pt.x, pt.y) { return Some(HitZone::SearchDrop); }
        if Self::rect_lang_drop().contains_pt(pt.x, pt.y) { return Some(HitZone::LangDrop); }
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
        let r = Self::rect_slider();
        let pad = 10;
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
            HitZone::SearchDrop => (Self::rect_search_drop(), SEARCH_ENGINES, self.settings.search_engine.as_str()),
            HitZone::LangDrop => (Self::rect_lang_drop(), LANGUAGES, self.settings.language.as_str()),
            _ => return,
        };
        unsafe {
            let Ok(menu) = CreatePopupMenu() else { return };
            for (idx, &(name, code)) in items.iter().enumerate() {
                let flags = MF_STRING | if code == current_code { MF_CHECKED } else { MF_UNCHECKED };
                let wide = to_wide(name);
                let _ = AppendMenuW(menu, flags, idx + 1, PCWSTR(wide.as_ptr()));
            }
            let mut pt = POINT { x: rect.left(), y: rect.bottom() + 2 };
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
        unsafe {
            let mem = CreateCompatibleDC(Some(hdc));
            let bmp = CreateCompatibleBitmap(hdc, WIN_W, WIN_H);
            let old_bmp = SelectObject(mem, bmp.into());

            // Window background
            let full = RECT { left: 0, top: 0, right: WIN_W, bottom: WIN_H };
            let bg = CreateSolidBrush(COLORREF(rgb(11, 14, 19)));
            let _ = FillRect(mem, &full, bg);
            let _ = DeleteObject(bg.into());

            let _ = SetBkMode(mem, TRANSPARENT);

            // Title bar text & caption buttons
            draw_text(mem, "Settings", RectI::new(28, 6, 220, 34), self.f_title, rgb(242, 246, 252), DT_LEFT | DT_VCENTER | DT_SINGLELINE);
            self.draw_caption_btn(mem, Self::rect_min(), false, self.hover == Some(HitZone::Minimize));
            self.draw_caption_btn(mem, Self::rect_close(), true, self.hover == Some(HitZone::Close));

            // Two rounded cards
            draw_round_box(mem, Self::rect_left_card(), 14, rgb(21, 27, 35), rgb(40, 51, 65));
            draw_round_box(mem, Self::rect_right_card(), 14, rgb(21, 27, 35), rgb(40, 51, 65));

            // Left Card: Activation
            draw_text(mem, "Activation", RectI::new(42, 78, 200, 28), self.f_section, rgb(242, 246, 252), DT_LEFT | DT_VCENTER | DT_SINGLELINE);
            if let Some((logo_bmp, lw, lh)) = self.logo_dib {
                let ldc = CreateCompatibleDC(Some(mem));
                let ol = SelectObject(ldc, logo_bmp.into());
                let _ = BitBlt(mem, 285, 76, lw, lh, Some(ldc), 0, 0, SRCCOPY);
                SelectObject(ldc, ol);
                let _ = DeleteDC(ldc);
            }

            draw_text(mem, "Shortcut key", RectI::new(42, 132, 160, 22), self.f_label, rgb(198, 210, 226), DT_LEFT | DT_VCENTER | DT_SINGLELINE);
            let remove_enabled = !self.recording && self.settings.shortcut.is_enabled();
            let remove_bg = if !remove_enabled { rgb(24, 30, 39) } else if self.hover == Some(HitZone::ShortcutRemove) { rgb(34, 46, 60) } else { rgb(27, 34, 44) };
            let remove_border = if remove_enabled && self.hover == Some(HitZone::ShortcutRemove) { rgb(102, 135, 183) } else { rgb(53, 65, 81) };
            draw_round_box(mem, Self::rect_remove(), 9, remove_bg, remove_border);
            draw_text(mem, "Remove", Self::rect_remove(), self.f_small, if remove_enabled { rgb(242, 246, 252) } else { rgb(115, 126, 140) }, DT_CENTER | DT_VCENTER | DT_SINGLELINE);

            let rec_label = if self.recording {
                self.pending_shortcut.map(|s| s.display_name()).unwrap_or_else(|| "Press shortcut…".into())
            } else if self.settings.shortcut.is_enabled() {
                self.settings.shortcut.display_name()
            } else {
                "Set shortcut".into()
            };
            let rec_bg = if self.hover == Some(HitZone::ShortcutRecord) || self.recording { rgb(34, 46, 60) } else { rgb(27, 34, 44) };
            let rec_border = if self.recording { rgb(135, 174, 238) } else if self.hover == Some(HitZone::ShortcutRecord) { rgb(102, 135, 183) } else { rgb(53, 65, 81) };
            draw_round_box(mem, Self::rect_record(), 9, rec_bg, rec_border);
            draw_text(mem, &rec_label, Self::rect_record().inflate(-8, 0), self.f_label, rgb(242, 246, 252), DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);

            if let Some(msg) = &self.status_msg {
                draw_text(mem, msg, RectI::new(42, 208, 275, 28), self.f_small, rgb(146, 157, 173), DT_LEFT | DT_WORDBREAK);
            }

            // Hold duration + Slider
            draw_text(mem, "Hold duration", RectI::new(42, 244, 170, 20), self.f_label, rgb(198, 210, 226), DT_LEFT | DT_VCENTER | DT_SINGLELINE);
            let ms_text = format!("{} ms", self.settings.hold_milliseconds);
            draw_text(mem, &ms_text, RectI::new(220, 244, 97, 20), self.f_small, rgb(156, 195, 255), DT_RIGHT | DT_VCENTER | DT_SINGLELINE);
            self.draw_slider(mem, Self::rect_slider());

            // Divider
            let div = RECT { left: 42, top: 316, right: 317, bottom: 317 };
            let div_br = CreateSolidBrush(COLORREF(rgb(44, 57, 73)));
            let _ = FillRect(mem, &div, div_br);
            let _ = DeleteObject(div_br.into());

            // Launch at sign-in toggle
            self.draw_toggle(mem, RectI::new(42, 345, 43, 25), self.startup_enabled);
            draw_text(mem, "Launch at sign-in", RectI::new(98, 338, 220, 20), self.f_label, rgb(198, 210, 226), DT_LEFT | DT_VCENTER | DT_SINGLELINE);
            draw_text(mem, "Keep the app ready in the tray", RectI::new(98, 359, 220, 18), self.f_small, rgb(146, 157, 173), DT_LEFT | DT_VCENTER | DT_SINGLELINE);

            // Right Card: Text and search
            draw_text(mem, "Text and search", RectI::new(373, 78, 260, 28), self.f_section, rgb(242, 246, 252), DT_LEFT | DT_VCENTER | DT_SINGLELINE);
            draw_text(mem, "Read text with", RectI::new(373, 126, 260, 20), self.f_label, rgb(198, 210, 226), DT_LEFT | DT_VCENTER | DT_SINGLELINE);
            draw_text(mem, "Automatic multilingual OCR (PP-OCRv6)", RectI::new(373, 150, 275, 20), self.f_small, rgb(146, 157, 173), DT_LEFT | DT_VCENTER | DT_SINGLELINE);

            draw_text(mem, "Search with", RectI::new(373, 186, 260, 20), self.f_label, rgb(198, 210, 226), DT_LEFT | DT_VCENTER | DT_SINGLELINE);
            let search_name = SEARCH_ENGINES.iter().find(|x| x.1 == self.settings.search_engine).map_or("Google", |x| x.0);
            self.draw_dropdown(mem, Self::rect_search_drop(), search_name, self.hover == Some(HitZone::SearchDrop));

            draw_text(mem, "Translate to", RectI::new(373, 268, 260, 20), self.f_label, rgb(198, 210, 226), DT_LEFT | DT_VCENTER | DT_SINGLELINE);
            let lang_name = LANGUAGES.iter().find(|x| x.1 == self.settings.language).map_or("English", |x| x.0);
            self.draw_dropdown(mem, Self::rect_lang_drop(), lang_name, self.hover == Some(HitZone::LangDrop));

            // Window outer border
            let pen = CreatePen(PS_SOLID, 1, COLORREF(rgb(40, 51, 65)));
            let hollow = windows::Win32::Graphics::Gdi::GetStockObject(windows::Win32::Graphics::Gdi::HOLLOW_BRUSH);
            let op = SelectObject(mem, pen.into());
            let ob = SelectObject(mem, hollow);
            let _ = windows::Win32::Graphics::Gdi::Rectangle(mem, 0, 0, WIN_W, WIN_H);
            SelectObject(mem, op);
            SelectObject(mem, ob);
            let _ = DeleteObject(pen.into());

            let _ = BitBlt(hdc, 0, 0, WIN_W, WIN_H, Some(mem), 0, 0, SRCCOPY);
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
            let pen = CreatePen(PS_SOLID, 1, COLORREF(rgb(242, 246, 252)));
            let op = SelectObject(hdc, pen.into());
            let cx = r.x + r.width / 2;
            let cy = r.y + r.height / 2;
            if is_close {
                let _ = MoveToEx(hdc, cx - 5, cy - 5, None);
                let _ = LineTo(hdc, cx + 6, cy + 6);
                let _ = MoveToEx(hdc, cx + 5, cy - 5, None);
                let _ = LineTo(hdc, cx - 6, cy + 6);
            } else {
                let _ = MoveToEx(hdc, cx - 5, cy, None);
                let _ = LineTo(hdc, cx + 6, cy);
            }
            SelectObject(hdc, op);
            let _ = DeleteObject(pen.into());
        }
    }

    fn draw_slider(&self, hdc: HDC, r: RectI) {
        unsafe {
            let pad = 10;
            let cy = r.y + r.height / 2;
            let track_w = (r.width - pad * 2).max(1);
            let ratio = ((self.settings.hold_milliseconds - 200) as f64 / 800.0).clamp(0.0, 1.0);
            let thumb_x = r.x + pad + (ratio * track_w as f64).round() as i32;

            draw_round_box(hdc, RectI::new(r.x + pad, cy - 2, track_w, 4), 2, rgb(54, 66, 82), rgb(54, 66, 82));
            if thumb_x > r.x + pad + 4 {
                draw_round_box(hdc, RectI::new(r.x + pad, cy - 2, thumb_x - (r.x + pad), 4), 2, rgb(109, 164, 245), rgb(109, 164, 245));
            }
            let tb = CreateSolidBrush(COLORREF(rgb(236, 244, 255)));
            let tp = CreatePen(PS_SOLID, 2, COLORREF(rgb(141, 185, 252)));
            let ob = SelectObject(hdc, tb.into());
            let op = SelectObject(hdc, tp.into());
            let _ = Ellipse(hdc, thumb_x - 9, cy - 9, thumb_x + 9, cy + 9);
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
            let tx = if checked { r.right() - 22 } else { r.left() + 3 };
            let thumb = CreateSolidBrush(COLORREF(if checked { rgb(255, 255, 255) } else { rgb(220, 229, 242) }));
            let pen = CreatePen(PS_SOLID, 1, COLORREF(track));
            let ob = SelectObject(hdc, thumb.into());
            let op = SelectObject(hdc, pen.into());
            let _ = Ellipse(hdc, tx, r.top() + 3, tx + 19, r.top() + 22);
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
            draw_round_box(hdc, r, 9, fill, border);
            let sep = CreatePen(PS_SOLID, 1, COLORREF(rgb(48, 59, 73)));
            let op = SelectObject(hdc, sep.into());
            let _ = MoveToEx(hdc, r.right() - 35, r.top() + 8, None);
            let _ = LineTo(hdc, r.right() - 35, r.bottom() - 8);
            SelectObject(hdc, op);
            let _ = DeleteObject(sep.into());

            let chev = CreatePen(PS_SOLID, 2, COLORREF(rgb(168, 182, 201)));
            let op2 = SelectObject(hdc, chev.into());
            let cx = r.right() - 18;
            let cy = r.top() + r.height / 2;
            let _ = MoveToEx(hdc, cx - 4, cy - 2, None);
            let _ = LineTo(hdc, cx, cy + 2);
            let _ = LineTo(hdc, cx + 4, cy - 2);
            SelectObject(hdc, op2);
            let _ = DeleteObject(chev.into());

            draw_text(hdc, text, RectI::new(r.left() + 12, r.top(), r.width - 50, r.height), self.f_body, rgb(242, 246, 252), DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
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

pub fn create_settings_window(host_hwnd: HWND, settings: AppSettings) -> HWND {
    register_class();
    let sx = unsafe { GetSystemMetrics(SM_CXSCREEN) };
    let sy = unsafe { GetSystemMetrics(SM_CYSCREEN) };
    let x = ((sx - WIN_W) / 2).max(0);
    let y = ((sy - WIN_H) / 2).max(0);
    let state = Box::new(SettingsState::new(host_hwnd, settings));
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
            WIN_W,
            WIN_H,
            None,
            None,
            GetModuleHandleW(None).ok().map(Into::into),
            Some(ptr as *const _),
        )
        .unwrap_or_default()
    };
    if !hwnd.is_invalid() {
        unsafe {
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
                Some(z @ (HitZone::SearchDrop | HitZone::LangDrop)) => st.show_dropdown(z),
                _ if pt.y < 44 => unsafe {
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

fn decode_logo_dib() -> Option<(HBITMAP, i32, i32)> {
    let dyn_img = image::load_from_memory(LOGO_PNG).ok()?;
    let resized = dyn_img.resize_exact(32, 32, image::imageops::FilterType::Lanczos3);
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
