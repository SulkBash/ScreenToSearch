use std::collections::HashSet;
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Instant;

use sts_core::entities::{
    detect_entities, parse_code_payload, DetectedColor, DetectedEntities, ParsedCodePayload,
};
use sts_core::layout::{build_text_groups, group_at, TextGroup};
use sts_core::models::{
    OcrDocument, OcrLine, OcrWord, PixelBounds, PointI, QrCodeTarget, RawBgraImage, RectI,
};
use sts_core::ocr::preprocess::resize_bgra;
use sts_core::ocr::OcrOptions;
use sts_core::selection::{
    character_count, character_indices, flatten, move_character, position_at, selected_bounds,
    slice_range, tap_range, text_between, text_for_indices, text_for_range, word_bounds,
    words_inside, OcrDocumentBuilder, OcrHit, OcrHitIndex, OcrTextPosition, OcrTextRange,
};
use sts_core::settings::{search_url, translate_url, AppSettings};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, CreateDIBSection,
    CreateFontW, CreatePen, CreatePolygonRgn, CreateSolidBrush, DeleteDC, DeleteObject,
    DrawTextW, EndPaint, ExcludeClipRect, FillRect, GetDC, InvalidateRect, LineTo, MoveToEx,
    Polygon, Rectangle, ReleaseDC, RestoreDC, RoundRect, SaveDC, ScreenToClient, SelectClipRgn,
    SelectObject, SetBkMode, SetTextColor, ValidateRect, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
    CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DEFAULT_PITCH, DEFAULT_QUALITY, DIB_RGB_COLORS,
    DT_CENTER, DT_END_ELLIPSIS, DT_LEFT, DT_SINGLELINE, DT_VCENTER, DT_WORDBREAK, FW_NORMAL,
    FW_SEMIBOLD, HBITMAP, HDC, HFONT, OUT_DEFAULT_PRECIS, PAINTSTRUCT, PS_DASH, PS_SOLID, SRCCOPY,
    TRANSPARENT, WINDING,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, GetKeyState, ReleaseCapture, SendInput, SetActiveWindow, SetCapture,
    SetFocus, TrackMouseEvent, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY,
    KEYEVENTF_KEYUP, TME_LEAVE, TRACKMOUSEEVENT, VK_MENU,
};
use windows::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, CreateWindowExW, DefWindowProcW, DestroyWindow, GetCursorPos,
    GetForegroundWindow, GetWindowLongPtrW, GetWindowThreadProcessId, KillTimer, LoadCursorW,
    PostMessageW, RegisterClassW, SetCursor, SetForegroundWindow, SetTimer, SetWindowLongPtrW,
    SetWindowPos, ShowWindow, CS_DBLCLKS, GWLP_USERDATA, HCURSOR, HWND_TOPMOST, IDC_CROSS,
    IDC_HAND, IDC_SIZEALL, IDC_SIZENESW, IDC_SIZENS, IDC_SIZENWSE, IDC_SIZEWE, SWP_NOACTIVATE,
    SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOSIZE, SWP_SHOWWINDOW, SW_SHOW, SW_SHOWNOACTIVATE,
    WM_DESTROY, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP,
    WM_MOUSEMOVE, WM_PAINT, WM_RBUTTONUP, WM_SETCURSOR, WM_SYSKEYDOWN, WM_SYSKEYUP, WM_TIMER,
    WNDCLASSW, WS_EX_TOPMOST, WS_POPUP,
};

use crate::capture::MonitorFrame;
use crate::d2d::{rgba, D2dOverlayRenderer};
use crate::history;
use crate::win_util::{copy_bgra_to_clipboard, copy_text_to_clipboard, open_url, to_wide};
use crate::worker;

const OVERLAY_CLASS: &str = "ScreenToSearchRustOverlay";

const WM_MOUSELEAVE: u32 = 0x02A3;
const ANIM_TIMER_ID: usize = 1;
const COPIED_CLOSE_TIMER_ID: usize = 2;

const WM_APP_QR_READY: u32 = 0x8000 + 101;
const WM_APP_OCR_PARTIAL: u32 = 0x8000 + 102;
const WM_APP_OCR_FINAL: u32 = 0x8000 + 103;
const WM_APP_CROP_OCR: u32 = 0x8000 + 104;
const WM_APP_POINT_OCR: u32 = 0x8000 + 105;

pub const WM_APP_OVERLAY_CLOSED: u32 = 0x8000 + 30;
pub const WM_APP_PIN_CAPTURE: u32 = 0x8000 + 31;
pub const WM_APP_SAVE_CAPTURE: u32 = 0x8000 + 32;

pub struct PinCaptureRequest {
    pub image: RawBgraImage,
    pub screen_x: i32,
    pub screen_y: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectionMode {
    Smart,
    Text,
    Rectangle,
    Lasso,
    Eyedropper,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ResizeHandle {
    Nw,
    N,
    Ne,
    E,
    Se,
    S,
    Sw,
    W,
    Move,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ButtonAction {
    ModeSmart,
    ModeText,
    ModeRect,
    ModeLasso,
    ModeEyedropper,
    Close,
    SearchText,
    Translate,
    CopyText,
    CopyImage,
    PinImage,
    SaveImage,
    OpenEntityUrl,
    SendEntityEmail,
    CopyEntityColor,
    OpenQrLink,
    CopyWifiPassword,
    CopyWifiSsid,
    CopyQrContents,
}

#[derive(Debug, Clone)]
struct UiButton {
    rect: RectI,
    label: String,
    action: ButtonAction,
    swatch_rgb: Option<(u8, u8, u8)>,
}

#[derive(Debug, Clone)]
struct SelectionState {
    mode: SelectionMode,
    bounds: RectI,
    polygon: Option<Vec<PointI>>,
    first_word: Option<usize>,
    selected_words: Option<HashSet<usize>>,
    char_range: Option<OcrTextRange>,
    qr_code: Option<QrCodeTarget>,
    auto_classify: bool,
    text: String,
    text_ready: bool,
    entities: DetectedEntities,
}

struct CropOcrMsg {
    version: u64,
    text: String,
}

struct PointOcrMsg {
    version: u64,
    point: PointI,
    area: RectI,
    doc: OcrDocument,
}

struct SurfaceState {
    hwnd: HWND,
    host_hwnd: HWND,
    monitor_origin: PointI,
    dpi: u32,
    settings: AppSettings,
    frame: Arc<RawBgraImage>,
    frame_dib: HBITMAP,
    shaded_dib: HBITMAP,
    d2d: Option<D2dOverlayRenderer>,
    d2d_attempted: bool,
    opened_at: Instant,
    scrim_alpha: f32,
    cancel: Arc<AtomicBool>,
    width: i32,
    height: i32,

    lines: Vec<OcrLine>,
    hits: Vec<OcrHit>,
    hit_index: OcrHitIndex,
    groups: Vec<TextGroup>,
    word_groups: Vec<Option<usize>>,
    qr_targets: Vec<QrCodeTarget>,

    mode: SelectionMode,
    selection: Option<SelectionState>,
    history: Vec<Option<SelectionState>>,
    selection_version: u64,
    ocr_scanning: bool,
    copied_feedback: Option<ButtonAction>,
    toast_text: Option<String>,
    mouse_tracking: bool,
    loupe_pinned: bool,
    cursor_pos: Option<PointI>,

    dragging: bool,
    active_handle: Option<ResizeHandle>,
    resize_origin: RectI,
    start: Option<PointI>,
    drawing: Vec<PointI>,
    drag_word_start: Option<usize>,
    drag_group: Option<usize>,

    hover_word: Option<usize>,
    hover_char: Option<OcrTextPosition>,
    hover_line: Option<usize>,
    hover_qr: Option<usize>,
    hover_btn: Option<ButtonAction>,
    hover_handle: Option<ResizeHandle>,

    focused_word: Option<usize>,
    focused_char: usize,
    keyboard_anchor: Option<OcrTextPosition>,

    toolbar_rect: RectI,
    toolbar_buttons: Vec<UiButton>,
    action_panel_rect: RectI,
    action_buttons: Vec<UiButton>,
    qr_panel_rect: RectI,
    qr_buttons: Vec<UiButton>,

    font_ui: HFONT,
    font_small: HFONT,
}

impl SurfaceState {
    fn new(
        frame: MonitorFrame,
        settings: AppSettings,
        host_hwnd: HWND,
        cancel: Arc<AtomicBool>,
    ) -> Self {
        let dpi = frame.monitor.dpi_x.max(96);
        let monitor_origin = PointI::new(frame.monitor.bounds.x, frame.monitor.bounds.y);
        let w = frame.image.width as i32;
        let h = frame.image.height as i32;
        let (frame_dib, shaded_dib) = create_frame_dibs(&frame.image);
        let font_ui = create_font(scale_px(15, dpi), FW_SEMIBOLD.0 as i32);
        let font_small = create_font(scale_px(13, dpi), FW_NORMAL.0 as i32);

        let mut st = Self {
            hwnd: HWND::default(),
            host_hwnd,
            monitor_origin,
            dpi,
            settings,
            frame: Arc::new(frame.image),
            frame_dib,
            shaded_dib,
            d2d: None,
            d2d_attempted: false,
            opened_at: Instant::now(),
            scrim_alpha: 0.0,
            cancel,
            width: w,
            height: h,
            lines: Vec::new(),
            hits: Vec::new(),
            hit_index: OcrHitIndex::new(&[]),
            groups: Vec::new(),
            word_groups: Vec::new(),
            qr_targets: Vec::new(),
            mode: SelectionMode::Smart,
            selection: None,
            history: Vec::new(),
            selection_version: 0,
            ocr_scanning: true,
            copied_feedback: None,
            toast_text: None,
            mouse_tracking: false,
            loupe_pinned: false,
            cursor_pos: None,
            dragging: false,
            active_handle: None,
            resize_origin: RectI::default(),
            start: None,
            drawing: Vec::new(),
            drag_word_start: None,
            drag_group: None,
            hover_word: None,
            hover_char: None,
            hover_line: None,
            hover_qr: None,
            hover_btn: None,
            hover_handle: None,
            focused_word: None,
            focused_char: 0,
            keyboard_anchor: None,
            toolbar_rect: RectI::default(),
            toolbar_buttons: Vec::new(),
            action_panel_rect: RectI::default(),
            action_buttons: Vec::new(),
            qr_panel_rect: RectI::default(),
            qr_buttons: Vec::new(),
            font_ui,
            font_small,
        };
        st.layout_toolbar();
        st
    }

    #[inline]
    fn s(&self, px: i32) -> i32 {
        scale_px(px, self.dpi)
    }

    fn ensure_d2d(&mut self) {
        if self.d2d_attempted || self.hwnd.is_invalid() || (self.hwnd.0 as usize) <= 16 {
            return;
        }
        self.d2d_attempted = true;
        if let Ok(renderer) = D2dOverlayRenderer::new(self.hwnd, &self.frame, self.dpi) {
            self.d2d = Some(renderer);
        }
    }

    fn has_resizable_rect(&self) -> bool {
        self.selection.as_ref().is_some_and(|sel| {
            sel.qr_code.is_none()
                && sel.polygon.is_none()
                && sel.selected_words.is_none()
                && sel.char_range.is_none()
                && !sel.bounds.is_empty()
        })
    }

    fn hit_test_resize_handle(&self, pt: PointI) -> Option<ResizeHandle> {
        if !self.has_resizable_rect() {
            return None;
        }
        let r = self.selection.as_ref()?.bounds;
        let tol = self.s(10).max(8);
        let mx = r.left() + r.width / 2;
        let my = r.top() + r.height / 2;
        let points = [
            (ResizeHandle::Nw, PointI::new(r.left(), r.top())),
            (ResizeHandle::Ne, PointI::new(r.right(), r.top())),
            (ResizeHandle::Se, PointI::new(r.right(), r.bottom())),
            (ResizeHandle::Sw, PointI::new(r.left(), r.bottom())),
            (ResizeHandle::N, PointI::new(mx, r.top())),
            (ResizeHandle::E, PointI::new(r.right(), my)),
            (ResizeHandle::S, PointI::new(mx, r.bottom())),
            (ResizeHandle::W, PointI::new(r.left(), my)),
        ];
        for (h, hp) in points {
            if (pt.x - hp.x).abs() <= tol && (pt.y - hp.y).abs() <= tol {
                return Some(h);
            }
        }
        if r.inflate(-tol / 2, -tol / 2).contains_pt(pt.x, pt.y) {
            return Some(ResizeHandle::Move);
        }
        None
    }

    fn show_loupe_now(&self) -> bool {
        if self.cursor_pos.is_none() {
            return false;
        }
        if self.mode == SelectionMode::Eyedropper {
            return true;
        }
        if self.loupe_pinned {
            return true;
        }
        let alt_held = unsafe { (GetKeyState(0x12) as u16 & 0x8000) != 0 };
        if alt_held {
            return true;
        }
        self.active_handle.is_some()
            || (self.dragging
                && matches!(self.mode, SelectionMode::Rectangle | SelectionMode::Lasso))
    }

    fn is_action_enabled(&self, action: ButtonAction) -> bool {
        match action {
            ButtonAction::SearchText | ButtonAction::Translate | ButtonAction::CopyText => self
                .selection
                .as_ref()
                .is_some_and(|sel| sel.text_ready && !sel.text.trim().is_empty()),
            ButtonAction::OpenEntityUrl => self
                .selection
                .as_ref()
                .is_some_and(|sel| sel.entities.url.is_some()),
            ButtonAction::SendEntityEmail => self
                .selection
                .as_ref()
                .is_some_and(|sel| sel.entities.email.is_some()),
            ButtonAction::CopyEntityColor => self
                .selection
                .as_ref()
                .is_some_and(|sel| sel.entities.color.is_some()),
            ButtonAction::OpenQrLink => self.selection.as_ref().is_some_and(|sel| {
                sel.qr_code
                    .as_ref()
                    .and_then(|q| parse_code_payload(&q.text, q.format).open_url())
                    .is_some()
            }),
            ButtonAction::CopyWifiPassword => self.selection.as_ref().is_some_and(|sel| {
                sel.qr_code.as_ref().is_some_and(|q| {
                    matches!(
                        parse_code_payload(&q.text, q.format),
                        ParsedCodePayload::Wifi { password, .. } if !password.is_empty()
                    )
                })
            }),
            ButtonAction::CopyWifiSsid => self.selection.as_ref().is_some_and(|sel| {
                sel.qr_code.as_ref().is_some_and(|q| {
                    matches!(
                        parse_code_payload(&q.text, q.format),
                        ParsedCodePayload::Wifi { .. }
                    )
                })
            }),
            _ => true,
        }
    }

    fn rebuild_text_targets(&mut self) {
        let doc = OcrDocument { text: String::new(), lines: self.lines.clone() };
        self.hits = flatten(&doc);
        if let Some(fw) = self.focused_word {
            if fw < self.hits.len() {
                self.focused_char = self.focused_char.min(character_count(&self.hits[fw].word) - 1);
            } else {
                self.focused_word = None;
            }
        }
        self.hit_index = OcrHitIndex::new(&self.hits);
        self.groups = build_text_groups(&self.hits);
        self.word_groups = vec![None; self.hits.len()];
        for (gi, g) in self.groups.iter().enumerate() {
            for &wi in &g.word_indices {
                if wi < self.word_groups.len() {
                    self.word_groups[wi] = Some(gi);
                }
            }
        }
    }

    fn layout_toolbar(&mut self) {
        let margin = self.s(14);
        let pad = self.s(6);
        let gap = self.s(5);
        let bh = self.s(34);
        let specs: &[(&str, ButtonAction, i32)] = &[
            ("Smart (A)", ButtonAction::ModeSmart, self.s(86)),
            ("Text (T)", ButtonAction::ModeText, self.s(76)),
            ("Rect (R)", ButtonAction::ModeRect, self.s(76)),
            ("Lasso (L)", ButtonAction::ModeLasso, self.s(82)),
            ("Color (E)", ButtonAction::ModeEyedropper, self.s(82)),
            ("Close", ButtonAction::Close, self.s(64)),
        ];
        let btns_total: i32 = specs.iter().map(|s| s.2).sum::<i32>() + gap * (specs.len() as i32 - 1);
        let status_w = if self.ocr_scanning { self.s(84) } else { 0 };
        let desired_w = pad * 2 + btns_total + status_w;
        let tb_w = desired_w.min((self.width - margin * 2).max(self.s(260)));
        let tb_h = self.s(46);

        let top_left = PointI::new(margin, margin);
        let mut loc = top_left;
        if self.mode == SelectionMode::Smart && !self.qr_targets.is_empty() {
            let right = (self.width - tb_w - margin).max(margin);
            let bottom = (self.height - tb_h - margin).max(margin);
            let candidates = [
                top_left,
                PointI::new(right, margin),
                PointI::new(margin, bottom),
                PointI::new(right, bottom),
            ];
            for c in candidates {
                let r = RectI::new(c.x, c.y, tb_w, tb_h);
                if !self.qr_targets.iter().any(|q| q.bounds.intersects(r)) {
                    loc = c;
                    break;
                }
            }
        }
        self.toolbar_rect = RectI::new(loc.x, loc.y, tb_w, tb_h);
        let y = loc.y + pad;
        let mut x = loc.x + pad;
        let avail = (tb_w - pad * 2 - status_w - gap * (specs.len() as i32 - 1)).max(specs.len() as i32 * 40);
        let shrink = if btns_total > avail {
            avail as f64 / btns_total.max(1) as f64
        } else {
            1.0
        };
        self.toolbar_buttons = specs
            .iter()
            .map(|&(label, action, w)| {
                let eff_w = ((w as f64 * shrink).floor() as i32).max(self.s(44));
                let btn = UiButton {
                    rect: RectI::new(x, y, eff_w, bh),
                    label: label.to_string(),
                    action,
                    swatch_rgb: None,
                };
                x += eff_w + gap;
                btn
            })
            .collect();
    }

    fn layout_selection_panels(&mut self) {
        self.action_panel_rect = RectI::default();
        self.action_buttons.clear();
        self.qr_panel_rect = RectI::default();
        self.qr_buttons.clear();

        let Some(sel) = self.selection.clone() else { return };
        let edge = self.s(10);
        let gap_y = self.s(12);
        let min_top = self.s(68);

        if let Some(qr) = &sel.qr_code {
            let parsed = parse_code_payload(&qr.text, qr.format);
            let mut items: Vec<(String, ButtonAction, i32)> = Vec::new();
            match &parsed {
                ParsedCodePayload::WebUrl { .. } => {
                    items.push(("Open link".into(), ButtonAction::OpenQrLink, self.s(106)));
                }
                ParsedCodePayload::Email { .. } => {
                    items.push(("Send email".into(), ButtonAction::OpenQrLink, self.s(110)));
                }
                ParsedCodePayload::Geo { .. } => {
                    items.push(("Open map".into(), ButtonAction::OpenQrLink, self.s(106)));
                }
                ParsedCodePayload::Wifi { password, .. } => {
                    if !password.is_empty() {
                        items.push(("Copy password".into(), ButtonAction::CopyWifiPassword, self.s(132)));
                    }
                    items.push(("Copy SSID".into(), ButtonAction::CopyWifiSsid, self.s(104)));
                }
                ParsedCodePayload::VCard { email: Some(_), .. } => {
                    items.push(("Send email".into(), ButtonAction::OpenQrLink, self.s(110)));
                }
                _ => {}
            }
            items.push(("Copy contents".into(), ButtonAction::CopyQrContents, self.s(126)));

            let pad_x = self.s(10);
            let btn_gap = self.s(8);
            let btns_w: i32 = items.iter().map(|x| x.2).sum::<i32>()
                + btn_gap * (items.len().saturating_sub(1) as i32);
            let pw = (pad_x * 2 + btns_w)
                .max(self.s(420))
                .min((self.width - edge * 2).max(self.s(260)));
            let ph = self.s(124);
            let x = (sel.bounds.left() + (sel.bounds.width - pw) / 2)
                .clamp(edge, (self.width - pw - edge).max(edge));
            let below = sel.bounds.bottom() + gap_y;
            let y = if below + ph <= self.height - edge {
                below
            } else {
                (sel.bounds.top() - ph - gap_y)
                    .max(min_top)
                    .min((self.height - ph - edge).max(edge))
            };
            self.qr_panel_rect = RectI::new(x, y, pw, ph);
            let mut bx = x + pad_x;
            let by = y + ph - self.s(42);
            let bh = self.s(34);
            for (label, action, w) in items {
                self.qr_buttons.push(UiButton {
                    rect: RectI::new(bx, by, w, bh),
                    label,
                    action,
                    swatch_rgb: None,
                });
                bx += w + btn_gap;
            }
        } else {
            let pad_x = self.s(8);
            let btn_gap = self.s(6);
            let bh = self.s(34);

            let mut specs: Vec<(String, ButtonAction, i32, Option<(u8, u8, u8)>)> = Vec::new();
            if sel.entities.url.is_some() {
                specs.push(("Open link".into(), ButtonAction::OpenEntityUrl, self.s(94), None));
            }
            if sel.entities.email.is_some() {
                specs.push(("Email".into(), ButtonAction::SendEntityEmail, self.s(72), None));
            }
            if let Some(col) = &sel.entities.color {
                specs.push((
                    col.hex.clone(),
                    ButtonAction::CopyEntityColor,
                    self.s(108),
                    Some((col.r, col.g, col.b)),
                ));
            }
            specs.push(("Search".into(), ButtonAction::SearchText, self.s(82), None));
            specs.push(("Translate".into(), ButtonAction::Translate, self.s(92), None));
            specs.push(("Copy text".into(), ButtonAction::CopyText, self.s(96), None));
            specs.push(("Copy image".into(), ButtonAction::CopyImage, self.s(104), None));
            specs.push(("Pin".into(), ButtonAction::PinImage, self.s(58), None));
            specs.push(("Save".into(), ButtonAction::SaveImage, self.s(64), None));

            let desired_btns: i32 = specs.iter().map(|s| s.2).sum::<i32>()
                + btn_gap * (specs.len() as i32 - 1);
            let desired_pw = pad_x * 2 + desired_btns;
            let max_pw = (self.width - edge * 2).max(self.s(260));
            let pw = desired_pw.min(max_pw);
            let ph = self.s(48);
            let x = (sel.bounds.left() + (sel.bounds.width - pw) / 2)
                .clamp(edge, (self.width - pw - edge).max(edge));
            let below = sel.bounds.bottom() + gap_y;
            let y = if below + ph <= self.height - edge {
                below
            } else {
                (sel.bounds.top() - ph - gap_y)
                    .max(min_top)
                    .min((self.height - ph - edge).max(edge))
            };
            self.action_panel_rect = RectI::new(x, y, pw, ph);

            let avail = (pw - pad_x * 2 - btn_gap * (specs.len() as i32 - 1)).max(specs.len() as i32 * 40);
            let shrink = if desired_btns > avail {
                avail as f64 / desired_btns.max(1) as f64
            } else {
                1.0
            };
            let mut bx = x + pad_x;
            let by = y + (ph - bh) / 2;
            for (label, action, w, swatch_rgb) in specs {
                let eff_w = ((w as f64 * shrink).floor() as i32).max(self.s(46));
                self.action_buttons.push(UiButton {
                    rect: RectI::new(bx, by, eff_w, bh),
                    label,
                    action,
                    swatch_rgb,
                });
                bx += eff_w + btn_gap;
            }
        }
    }

    fn hit_test_button(&self, pt: PointI) -> Option<ButtonAction> {
        for b in self
            .toolbar_buttons
            .iter()
            .chain(&self.action_buttons)
            .chain(&self.qr_buttons)
        {
            if b.rect.contains_pt(pt.x, pt.y) && self.is_action_enabled(b.action) {
                return Some(b.action);
            }
        }
        None
    }

    fn point_in_ui_panel(&self, pt: PointI) -> bool {
        self.toolbar_rect.contains_pt(pt.x, pt.y)
            || self.action_panel_rect.contains_pt(pt.x, pt.y)
            || self.qr_panel_rect.contains_pt(pt.x, pt.y)
    }

    fn set_mode(&mut self, mode: SelectionMode) {
        self.mode = mode;
        self.keyboard_anchor = None;
        self.hover_word = None;
        self.hover_line = None;
        self.hover_char = None;
        self.hover_qr = None;
        self.hover_handle = None;
        self.layout_toolbar();
        self.invalidate_all();
    }

    fn commit(&mut self, mut sel: SelectionState) {
        if sel.text_ready && !sel.text.trim().is_empty() && sel.qr_code.is_none() {
            sel.entities = detect_entities(&sel.text);
        }
        if self.history.len() >= 10 {
            self.history.remove(0);
        }
        self.history.push(self.selection.take());
        self.selection = Some(sel);
        self.selection_version += 1;
        self.layout_selection_panels();
        self.invalidate_all();
    }

    fn undo(&mut self) {
        if let Some(prev) = self.history.pop() {
            self.selection = prev;
            self.keyboard_anchor = None;
            self.selection_version += 1;
            self.layout_selection_panels();
            self.invalidate_all();
        }
    }

    fn clear_selection(&mut self) {
        if self.selection.is_none() {
            return;
        }
        if self.history.len() >= 10 {
            self.history.remove(0);
        }
        self.history.push(self.selection.take());
        self.keyboard_anchor = None;
        self.selection_version += 1;
        self.layout_selection_panels();
        self.invalidate_all();
    }

    fn invalidate_all(&self) {
        unsafe { let _ = InvalidateRect(Some(self.hwnd), None, false); }
    }

    fn invalidate_rect(&self, r: RectI) {
        if self.d2d.is_some() {
            self.invalidate_all();
            return;
        }
        if r.is_empty() { return; }
        let wr = RECT { left: r.left(), top: r.top(), right: r.right(), bottom: r.bottom() };
        unsafe { let _ = InvalidateRect(Some(self.hwnd), Some(&wr), false); }
    }

    fn find_qr_at(&self, pt: PointI) -> Option<usize> {
        if self.mode != SelectionMode::Smart {
            return None;
        }
        self.qr_targets.iter().position(|q| q.bounds.contains_pt(pt.x, pt.y))
    }

    fn find_word_at(&self, pt: PointI, extend_h: bool) -> Option<usize> {
        self.hit_index.word_at(&self.hits, pt, extend_h)
    }

    fn find_group_at(&self, pt: PointI, word_index: Option<usize>) -> Option<usize> {
        if let Some(wi) = word_index {
            return self.word_groups.get(wi).copied().flatten();
        }
        group_at(&self.groups, &self.hits, pt)
    }

    fn clamp(&self, pt: PointI) -> PointI {
        PointI::new(
            pt.x.clamp(0, (self.width - 1).max(0)),
            pt.y.clamp(0, (self.height - 1).max(0)),
        )
    }

    fn select_qr(&mut self, qr_idx: usize) {
        let qr = self.qr_targets[qr_idx].clone();
        if self.selection.as_ref().and_then(|s| s.qr_code.as_ref()) == Some(&qr) {
            return;
        }
        self.commit(SelectionState {
            mode: SelectionMode::Smart,
            bounds: qr.bounds,
            polygon: None,
            first_word: None,
            selected_words: None,
            char_range: None,
            text: qr.text.clone(),
            qr_code: Some(qr),
            auto_classify: false,
            text_ready: true,
            entities: DetectedEntities::default(),
        });
    }

    fn select_words(&mut self, first: usize, last: usize) {
        if self.hits.is_empty() { return; }
        let lo = first.min(last).min(self.hits.len() - 1);
        let hi = first.max(last).min(self.hits.len() - 1);
        let bounds = word_bounds(self.hits[lo..=hi].iter().map(|h| &h.word), (self.width, self.height));
        if bounds.is_empty() { return; }
        let set: HashSet<usize> = (lo..=hi).collect();
        let txt = text_between(&self.hits, lo, hi);
        self.commit(SelectionState {
            mode: SelectionMode::Text,
            bounds,
            polygon: None,
            first_word: Some(lo),
            selected_words: Some(set),
            char_range: None,
            qr_code: None,
            auto_classify: false,
            text: txt,
            text_ready: true,
            entities: DetectedEntities::default(),
        });
    }

    fn select_group(&mut self, gi: usize) {
        let g = &self.groups[gi];
        let bounds = word_bounds(g.word_indices.iter().map(|&i| &self.hits[i].word), (self.width, self.height));
        if bounds.is_empty() { return; }
        let set: HashSet<usize> = g.word_indices.iter().copied().collect();
        self.commit(SelectionState {
            mode: SelectionMode::Text,
            bounds,
            polygon: None,
            first_word: g.word_indices.first().copied(),
            selected_words: Some(set),
            char_range: None,
            qr_code: None,
            auto_classify: false,
            text: g.text.clone(),
            text_ready: true,
            entities: DetectedEntities::default(),
        });
    }

    fn select_characters(&mut self, range: OcrTextRange) {
        let words = slice_range(&self.hits, range);
        let bounds = word_bounds(words.iter(), (self.width, self.height));
        if bounds.is_empty() { return; }
        let txt = text_for_range(&self.hits, range, &words);
        self.commit(SelectionState {
            mode: SelectionMode::Text,
            bounds,
            polygon: None,
            first_word: Some(range.first.word_index),
            selected_words: None,
            char_range: Some(range),
            qr_code: None,
            auto_classify: false,
            text: txt,
            text_ready: true,
            entities: DetectedEntities::default(),
        });
    }

    fn select_at_point(&mut self, gi: usize, word_index: Option<usize>, pt: PointI) {
        if self.mode == SelectionMode::Text {
            if let Some(wi) = word_index {
                let pos = position_at(&self.hits, wi, pt);
                self.focused_word = Some(pos.word_index);
                self.focused_char = pos.character_index;
                self.keyboard_anchor = Some(pos);
                self.select_characters(OcrTextRange::between(pos, pos));
                return;
            }
        }
        let g = self.groups[gi].clone();
        if let Some((f, l)) = tap_range(&self.hits, &g, word_index, self.mode == SelectionMode::Text) {
            self.select_words(f, l);
        } else {
            self.select_group(gi);
        }
    }

    fn select_spatial_words(&mut self, area: RectI, words: &[usize]) {
        let wb = word_bounds(words.iter().map(|&i| &self.hits[i].word), (self.width, self.height));
        let bounds = area.union(wb);
        let txt = text_for_indices(&self.hits, words);
        self.commit(SelectionState {
            mode: SelectionMode::Text,
            bounds,
            polygon: None,
            first_word: None,
            selected_words: Some(words.iter().copied().collect()),
            char_range: None,
            qr_code: None,
            auto_classify: false,
            text: txt,
            text_ready: true,
            entities: DetectedEntities::default(),
        });
    }

    fn select_shape(&mut self, bounds: RectI, polygon: Option<Vec<PointI>>, auto_classify: bool) {
        if bounds.width < 8 || bounds.height < 8 {
            return;
        }
        let Ok(raw_crop) = self.frame.crop(bounds, polygon.as_deref(), polygon.is_some()) else {
            return;
        };
        // 2x upscale tiny crops for sharper recognition of small UI text
        let ocr_crop = if raw_crop.height < 52 || (raw_crop.width < 220 && raw_crop.height < 96) {
            resize_bgra(&raw_crop, raw_crop.width * 2, raw_crop.height * 2)
        } else {
            raw_crop
        };

        self.commit(SelectionState {
            mode: if auto_classify { SelectionMode::Rectangle } else { self.mode },
            bounds,
            polygon,
            first_word: None,
            selected_words: None,
            char_range: None,
            qr_code: None,
            auto_classify,
            text: String::new(),
            text_ready: false,
            entities: DetectedEntities::default(),
        });

        let version = self.selection_version;
        let hwnd_raw = self.hwnd.0 as isize;
        let cancel = self.cancel.clone();
        std::thread::spawn(move || {
            let opts = OcrOptions { max_side: 0, include_characters: false, ..Default::default() };
            let text = match worker::recognize_raw(&ocr_crop, opts, None, None, &cancel) {
                Ok(out) => out.document.text.trim().to_string(),
                Err(_) => String::new(),
            };
            if !cancel.load(Ordering::Relaxed) {
                let msg = Box::new(CropOcrMsg { version, text });
                unsafe {
                    let _ = PostMessageW(
                        Some(HWND(hwnd_raw as *mut _)),
                        WM_APP_CROP_OCR,
                        WPARAM(0),
                        LPARAM(Box::into_raw(msg) as isize),
                    );
                }
            }
        });
    }

    fn recognize_at_point(&self, pt: PointI) {
        let frame = RectI::new(0, 0, self.width, self.height);
        let area = RectI::new(pt.x - 120, pt.y - 55, 240, 110).intersect(frame);
        let Ok(crop) = self.frame.crop(area, None, false) else { return };
        let upscaled = resize_bgra(&crop, crop.width * 2, crop.height * 2);
        let version = self.selection_version;
        let hwnd_raw = self.hwnd.0 as isize;
        let cancel = self.cancel.clone();
        std::thread::spawn(move || {
            let opts = OcrOptions { max_side: 0, include_characters: true, ..Default::default() };
            if let Ok(mut out) = worker::recognize_raw(&upscaled, opts, None, None, &cancel) {
                // Map 2x upscaled coords back to 1x crop space
                scale_document(&mut out.document, 0.5);
                let msg = Box::new(PointOcrMsg { version, point: pt, area, doc: out.document });
                unsafe {
                    let _ = PostMessageW(
                        Some(HWND(hwnd_raw as *mut _)),
                        WM_APP_POINT_OCR,
                        WPARAM(0),
                        LPARAM(Box::into_raw(msg) as isize),
                    );
                }
            }
        });
    }

    fn pick_eyedropper_color(&mut self, pt: PointI, copy_rgb: bool) {
        let Some((r, g, b)) = self.frame.pixel_rgb(pt.x, pt.y) else { return };
        let col = DetectedColor::from_rgb(r, g, b);
        let text = if copy_rgb { col.rgb_text.clone() } else { col.hex.clone() };
        if copy_text_to_clipboard(self.hwnd, &text).is_ok() {
            history::push_color(col.hex, col.rgb_text);
            self.toast_text = Some(format!("Copied {text}"));
            self.invalidate_all();
            unsafe {
                let _ = SetTimer(Some(self.hwnd), COPIED_CLOSE_TIMER_ID, 240, None);
            }
        }
    }

    fn maybe_quick_copy(&mut self, force_shift: bool) {
        if !(self.settings.quick_copy_on_release || force_shift) {
            return;
        }
        let Some(sel) = &self.selection else { return };
        if sel.qr_code.is_some() {
            self.execute_action(ButtonAction::CopyQrContents);
        } else if sel.text_ready && !sel.text.trim().is_empty() {
            self.execute_action(ButtonAction::CopyText);
        } else if sel.mode == SelectionMode::Rectangle || sel.mode == SelectionMode::Lasso {
            self.execute_action(ButtonAction::CopyImage);
        }
    }

    fn execute_action(&mut self, action: ButtonAction) {
        match action {
            ButtonAction::ModeSmart => self.set_mode(SelectionMode::Smart),
            ButtonAction::ModeText => self.set_mode(SelectionMode::Text),
            ButtonAction::ModeRect => self.set_mode(SelectionMode::Rectangle),
            ButtonAction::ModeLasso => self.set_mode(SelectionMode::Lasso),
            ButtonAction::ModeEyedropper => self.set_mode(SelectionMode::Eyedropper),
            ButtonAction::Close => self.close_all(),
            ButtonAction::SearchText => {
                if let Some(sel) = &self.selection {
                    if !sel.text.trim().is_empty() {
                        history::push_text(sel.text.clone());
                        open_url(&search_url(&self.settings.search_engine, &sel.text));
                        self.close_all();
                    }
                }
            }
            ButtonAction::Translate => {
                if let Some(sel) = &self.selection {
                    if !sel.text.trim().is_empty() {
                        history::push_text(sel.text.clone());
                        open_url(&translate_url(&self.settings.language, &sel.text));
                        self.close_all();
                    }
                }
            }
            ButtonAction::CopyText => {
                if let Some(sel) = &self.selection {
                    let trimmed = sel.text.trim().to_string();
                    if sel.text_ready && !trimmed.is_empty() && copy_text_to_clipboard(self.hwnd, &trimmed).is_ok() {
                        history::push_text(trimmed);
                        self.trigger_copied_feedback(ButtonAction::CopyText);
                    }
                }
            }
            ButtonAction::CopyImage => {
                if let Some(sel) = &self.selection {
                    if let Ok(crop) = self.frame.crop(sel.bounds, sel.polygon.as_deref(), false) {
                        if copy_bgra_to_clipboard(self.hwnd, &crop).is_ok() {
                            history::push_image(crop);
                            self.trigger_copied_feedback(ButtonAction::CopyImage);
                        }
                    }
                }
            }
            ButtonAction::PinImage => {
                if let Some(sel) = &self.selection {
                    if let Ok(crop) = self.frame.crop(sel.bounds, sel.polygon.as_deref(), false) {
                        let req = Box::new(PinCaptureRequest {
                            image: crop,
                            screen_x: self.monitor_origin.x + sel.bounds.x,
                            screen_y: self.monitor_origin.y + sel.bounds.y,
                        });
                        unsafe {
                            let _ = PostMessageW(
                                Some(self.host_hwnd),
                                WM_APP_PIN_CAPTURE,
                                WPARAM(0),
                                LPARAM(Box::into_raw(req) as isize),
                            );
                        }
                        self.close_all();
                    }
                }
            }
            ButtonAction::SaveImage => {
                if let Some(sel) = &self.selection {
                    if let Ok(crop) = self.frame.crop(sel.bounds, sel.polygon.as_deref(), false) {
                        let boxed = Box::new(crop);
                        unsafe {
                            let _ = PostMessageW(
                                Some(self.host_hwnd),
                                WM_APP_SAVE_CAPTURE,
                                WPARAM(0),
                                LPARAM(Box::into_raw(boxed) as isize),
                            );
                        }
                        self.close_all();
                    }
                }
            }
            ButtonAction::OpenEntityUrl => {
                if let Some(url) = self.selection.as_ref().and_then(|s| s.entities.url.clone()) {
                    open_url(&url);
                    self.close_all();
                }
            }
            ButtonAction::SendEntityEmail => {
                if let Some(email) = self.selection.as_ref().and_then(|s| s.entities.email.clone()) {
                    open_url(&format!("mailto:{email}"));
                    self.close_all();
                }
            }
            ButtonAction::CopyEntityColor => {
                if let Some(col) = self.selection.as_ref().and_then(|s| s.entities.color.clone()) {
                    if copy_text_to_clipboard(self.hwnd, &col.hex).is_ok() {
                        history::push_color(col.hex, col.rgb_text);
                        self.trigger_copied_feedback(ButtonAction::CopyEntityColor);
                    }
                }
            }
            ButtonAction::OpenQrLink => {
                if let Some(url) = self
                    .selection
                    .as_ref()
                    .and_then(|s| s.qr_code.as_ref())
                    .and_then(|q| parse_code_payload(&q.text, q.format).open_url())
                {
                    open_url(&url);
                    self.close_all();
                }
            }
            ButtonAction::CopyWifiPassword => {
                if let Some(ParsedCodePayload::Wifi { password, .. }) = self
                    .selection
                    .as_ref()
                    .and_then(|s| s.qr_code.as_ref())
                    .map(|q| parse_code_payload(&q.text, q.format))
                {
                    if !password.is_empty() && copy_text_to_clipboard(self.hwnd, &password).is_ok() {
                        self.trigger_copied_feedback(ButtonAction::CopyWifiPassword);
                    }
                }
            }
            ButtonAction::CopyWifiSsid => {
                if let Some(ParsedCodePayload::Wifi { ssid, .. }) = self
                    .selection
                    .as_ref()
                    .and_then(|s| s.qr_code.as_ref())
                    .map(|q| parse_code_payload(&q.text, q.format))
                {
                    if !ssid.is_empty() && copy_text_to_clipboard(self.hwnd, &ssid).is_ok() {
                        history::push_text(ssid);
                        self.trigger_copied_feedback(ButtonAction::CopyWifiSsid);
                    }
                }
            }
            ButtonAction::CopyQrContents => {
                if let Some(sel) = &self.selection {
                    if copy_text_to_clipboard(self.hwnd, &sel.text).is_ok() {
                        history::push_text(sel.text.clone());
                        self.trigger_copied_feedback(ButtonAction::CopyQrContents);
                    }
                }
            }
        }
    }

    fn trigger_copied_feedback(&mut self, action: ButtonAction) {
        self.copied_feedback = Some(action);
        self.invalidate_rect(self.action_panel_rect);
        self.invalidate_rect(self.qr_panel_rect);
        unsafe {
            let _ = SetTimer(Some(self.hwnd), COPIED_CLOSE_TIMER_ID, 180, None);
        }
    }

    fn close_all(&self) {
        self.cancel.store(true, Ordering::Relaxed);
        unsafe {
            let _ = PostMessageW(Some(self.host_hwnd), WM_APP_OVERLAY_CLOSED, WPARAM(0), LPARAM(0));
        }
    }

    fn paint_d2d(&mut self) -> bool {
        self.ensure_d2d();
        let Some(d2d) = &self.d2d else { return false };

        d2d.begin();
        // 1. Frame + animated entrance scrim
        d2d.draw_frame_with_scrim(self.scrim_alpha);

        // 2. Unshaded selection area + border / resize handles
        if let Some(sel) = &self.selection {
            if sel.qr_code.is_none() || self.mode != SelectionMode::Smart {
                if let Some(poly) = sel.polygon.as_deref().filter(|p| p.len() >= 3) {
                    d2d.draw_unshaded_polygon(sel.bounds, poly);
                    d2d.draw_smooth_lasso(poly, true);
                } else {
                    d2d.draw_unshaded_rect(sel.bounds);
                    d2d.draw_selection_rect(sel.bounds, self.has_resizable_rect(), self.dpi);
                }
            }
        }

        // 3. Smart/Text Live Text-style soft pill highlights
        if matches!(self.mode, SelectionMode::Smart | SelectionMode::Text) {
            let (drag_range, drag_char_range, sel_words) = self.active_text_highlights();
            if let Some(cr) = drag_char_range {
                for wi in cr.first.word_index..=cr.last.word_index.min(self.hits.len().saturating_sub(1)) {
                    let w = &self.hits[wi].word;
                    let (f, l) = character_indices(cr, wi, w);
                    d2d.draw_text_pill(selected_bounds(w, f, l).to_rect_i32());
                }
            } else if let Some((lo, hi)) = drag_range {
                for wi in lo..=hi.min(self.hits.len().saturating_sub(1)) {
                    d2d.draw_text_pill(self.hits[wi].word.bounds.to_rect_i32());
                }
            } else if let Some(words) = sel_words {
                for &wi in words {
                    if wi < self.hits.len() {
                        d2d.draw_text_pill(self.hits[wi].word.bounds.to_rect_i32());
                    }
                }
            }

            for focus_wi in [
                self.hover_word,
                if self.focused_word != self.hover_word { self.focused_word } else { None },
            ] {
                if let Some(wi) = focus_wi {
                    if wi < self.hits.len() {
                        let b = self.focus_box_for_word(wi);
                        d2d.draw_hover_pill(b);
                    }
                }
            }
        }

        // 4. Smart mode QR & barcode highlights with format badge
        if self.mode == SelectionMode::Smart && !self.qr_targets.is_empty() {
            for (qi, qr) in self.qr_targets.iter().enumerate() {
                let active = self.hover_qr == Some(qi)
                    || self.selection.as_ref().and_then(|s| s.qr_code.as_ref()) == Some(qr);
                d2d.draw_barcode_highlight(qr.bounds, active, qr.format.display_name(), self.dpi);
            }
        }

        // 5. Active drag preview (rectangle or smooth Bezier lasso)
        if self.dragging && self.active_handle.is_none() {
            if let (Some(start), Some(&end)) = (self.start, self.drawing.last()) {
                if !is_tap(start, end) {
                    let area_drag = self.mode == SelectionMode::Rectangle
                        || (self.mode == SelectionMode::Smart && self.drag_group.is_none())
                        || (matches!(self.mode, SelectionMode::Smart | SelectionMode::Text)
                            && self.drag_group.is_some()
                            && self.find_word_at(end, true).is_none());
                    if area_drag {
                        let r = rect_between(start, end, self.width, self.height);
                        d2d.draw_unshaded_rect(r);
                        d2d.draw_selection_rect(r, false, self.dpi);
                    }
                }
                if self.mode == SelectionMode::Lasso && self.drawing.len() > 1 {
                    d2d.draw_smooth_lasso(&self.drawing, false);
                }
            }
        }

        // 6. Floating translucent glass toolbar, action bar, and QR/barcode panel
        self.draw_d2d_panel(d2d, self.toolbar_rect, &self.toolbar_buttons, None, true);
        if !self.action_panel_rect.is_empty() {
            self.draw_d2d_panel(d2d, self.action_panel_rect, &self.action_buttons, None, false);
        }
        if !self.qr_panel_rect.is_empty() {
            let qr_info = self
                .selection
                .as_ref()
                .and_then(|s| s.qr_code.as_ref())
                .map(|q| {
                    let parsed = parse_code_payload(&q.text, q.format);
                    (parsed.header_badge(q.format), parsed.preview_text())
                });
            self.draw_d2d_panel(
                d2d,
                self.qr_panel_rect,
                &self.qr_buttons,
                qr_info.as_ref().map(|(b, p)| (b.as_str(), p.as_str())),
                false,
            );
        }

        // 7. Pixel magnifying loupe (Eyedropper, Rectangle/Lasso drag, Resize, Alt, or Z toggle)
        if self.show_loupe_now() {
            if let Some(cur) = self.cursor_pos {
                d2d.draw_loupe(
                    &self.frame,
                    cur,
                    self.width,
                    self.height,
                    self.dpi,
                    self.mode == SelectionMode::Eyedropper,
                );
            }
        }

        // 8. Toast notification (e.g. Eyedropper color copied)
        if let Some(toast) = &self.toast_text {
            let tw = self.s(190);
            let th = self.s(38);
            let tx = (self.width - tw) / 2;
            let ty = self.s(74);
            let r = RectI::new(tx, ty, tw, th);
            d2d.draw_button(
                r,
                toast,
                self.s(10) as f32,
                rgba(36, 134, 88, 0.95),
                rgba(90, 206, 146, 0.95),
                rgba(255, 255, 255, 1.0),
                None,
                self.dpi,
            );
        }

        if d2d.end().is_err() {
            // Recreate render target on device loss next paint
            self.d2d = None;
            self.d2d_attempted = false;
        }
        true
    }

    fn draw_d2d_panel(
        &self,
        d2d: &D2dOverlayRenderer,
        panel: RectI,
        buttons: &[UiButton],
        code_preview: Option<(&str, &str)>,
        is_toolbar: bool,
    ) {
        if panel.is_empty() {
            return;
        }
        let radius = self.s(11).max(6) as f32;
        let btn_radius = self.s(7).max(4) as f32;
        d2d.draw_glass_panel(panel, radius);

        if let Some((badge, preview)) = code_preview {
            d2d.draw_code_preview_box(panel, badge, preview, self.dpi);
        }

        let scanning_crop = self.selection.as_ref().is_some_and(|s| !s.text_ready);
        for btn in buttons {
            let active_mode = matches!(
                (btn.action, self.mode),
                (ButtonAction::ModeSmart, SelectionMode::Smart)
                    | (ButtonAction::ModeText, SelectionMode::Text)
                    | (ButtonAction::ModeRect, SelectionMode::Rectangle)
                    | (ButtonAction::ModeLasso, SelectionMode::Lasso)
                    | (ButtonAction::ModeEyedropper, SelectionMode::Eyedropper)
            );
            let enabled = self.is_action_enabled(btn.action);
            let copied = self.copied_feedback == Some(btn.action);
            let hovered = enabled && self.hover_btn == Some(btn.action);
            let (fill, border, text_col) = if copied {
                (rgba(36, 134, 88, 0.96), rgba(88, 204, 144, 0.96), rgba(255, 255, 255, 1.0))
            } else if !enabled {
                (rgba(32, 40, 56, 0.72), rgba(54, 66, 86, 0.55), rgba(116, 130, 152, 0.85))
            } else if active_mode {
                (rgba(67, 118, 212, 0.96), rgba(114, 164, 246, 0.96), rgba(248, 251, 255, 1.0))
            } else if hovered {
                (rgba(62, 86, 136, 0.94), rgba(110, 146, 206, 0.92), rgba(248, 251, 255, 1.0))
            } else {
                (rgba(44, 60, 94, 0.86), rgba(78, 104, 152, 0.65), rgba(238, 244, 252, 0.98))
            };
            let label = if copied {
                "Copied!"
            } else if scanning_crop && btn.action == ButtonAction::CopyText {
                "Scanning…"
            } else {
                btn.label.as_str()
            };
            d2d.draw_button(
                btn.rect,
                label,
                btn_radius,
                fill,
                border,
                text_col,
                btn.swatch_rgb,
                self.dpi,
            );
        }

        if is_toolbar && self.ocr_scanning {
            if let Some(last_btn) = buttons.last() {
                let sx = last_btn.rect.right() + self.s(6);
                let ex = panel.right() - self.s(6);
                if ex > sx + self.s(20) {
                    d2d.draw_small_text_centered(
                        "Scanning…",
                        RectI::from_ltrb(sx, panel.top(), ex, panel.bottom()),
                        rgba(156, 198, 255, 0.95),
                    );
                }
            }
        }
    }

    fn active_text_highlights(&self) -> (Option<(usize, usize)>, Option<OcrTextRange>, Option<&HashSet<usize>>) {
        let mut drag_range: Option<(usize, usize)> = None;
        let mut drag_char_range: Option<OcrTextRange> = None;
        let mut sel_words: Option<&HashSet<usize>> = None;

        if self.dragging && self.active_handle.is_none() {
            if let (Some(gi), Some(start), Some(&end)) = (self.drag_group, self.start, self.drawing.last()) {
                if is_tap(start, end) {
                    if self.mode == SelectionMode::Text {
                        if let Some(wi) = self.drag_word_start {
                            let pos = position_at(&self.hits, wi, start);
                            drag_char_range = Some(OcrTextRange::between(pos, pos));
                        }
                    } else if let Some((f, l)) = tap_range(&self.hits, &self.groups[gi], self.drag_word_start, false) {
                        drag_range = Some((f, l));
                    }
                } else if let (Some(ws), Some(we)) = (self.drag_word_start, self.find_word_at(end, true)) {
                    if self.mode == SelectionMode::Smart {
                        drag_range = Some((ws.min(we), ws.max(we)));
                    } else {
                        drag_char_range = Some(OcrTextRange::between(
                            position_at(&self.hits, ws, start),
                            position_at(&self.hits, we, end),
                        ));
                    }
                }
            }
        } else if let Some(sel) = &self.selection {
            if sel.mode == SelectionMode::Text {
                sel_words = sel.selected_words.as_ref();
                drag_char_range = sel.char_range;
            }
        }
        (drag_range, drag_char_range, sel_words)
    }

    fn focus_box_for_word(&self, wi: usize) -> RectI {
        if self.mode == SelectionMode::Text {
            let ci = if Some(wi) == self.hover_word {
                self.hover_char.map(|p| p.character_index)
            } else if Some(wi) == self.focused_word {
                Some(self.focused_char)
            } else {
                None
            };
            match ci {
                Some(c) => selected_bounds(&self.hits[wi].word, c, c).to_rect_i32(),
                None => self.hits[wi].word.bounds.to_rect_i32(),
            }
        } else {
            self.hits[wi].word.bounds.to_rect_i32()
        }
    }

    /// GDI fallback renderer (also used by offscreen demo harness `tools/native_demo.rs`).
    fn paint(&self, hdc: HDC, dirty: RECT) {
        unsafe {
            let clip = RectI::from_ltrb(dirty.left, dirty.top, dirty.right, dirty.bottom)
                .intersect(RectI::new(0, 0, self.width, self.height));
            if clip.is_empty() {
                return;
            }

            let mem_dc = CreateCompatibleDC(Some(hdc));
            let back_bmp = CreateCompatibleBitmap(hdc, clip.width, clip.height);
            let old_back = SelectObject(mem_dc, back_bmp.into());

            let src_dc = CreateCompatibleDC(Some(hdc));
            let ox = -clip.x;
            let oy = -clip.y;

            let old_src = SelectObject(src_dc, self.shaded_dib.into());
            let _ = BitBlt(mem_dc, 0, 0, clip.width, clip.height, Some(src_dc), clip.x, clip.y, SRCCOPY);

            if let Some(sel) = &self.selection {
                if sel.qr_code.is_none() || self.mode != SelectionMode::Smart {
                    let inter = sel.bounds.intersect(clip);
                    if !inter.is_empty() {
                        SelectObject(src_dc, self.frame_dib.into());
                        if let Some(poly) = sel.polygon.as_deref().filter(|p| p.len() >= 3) {
                            let saved = SaveDC(mem_dc);
                            let pts: Vec<POINT> = poly.iter().map(|p| POINT { x: p.x + ox, y: p.y + oy }).collect();
                            let rgn = CreatePolygonRgn(&pts, WINDING);
                            SelectClipRgn(mem_dc, Some(rgn));
                            let _ = BitBlt(
                                mem_dc,
                                inter.x + ox,
                                inter.y + oy,
                                inter.width,
                                inter.height,
                                Some(src_dc),
                                inter.x,
                                inter.y,
                                SRCCOPY,
                            );
                            let _ = DeleteObject(rgn.into());
                            let _ = RestoreDC(mem_dc, saved);
                        } else {
                            let _ = BitBlt(
                                mem_dc,
                                inter.x + ox,
                                inter.y + oy,
                                inter.width,
                                inter.height,
                                Some(src_dc),
                                inter.x,
                                inter.y,
                                SRCCOPY,
                            );
                        }
                    }
                    draw_outline(mem_dc, sel.bounds, sel.polygon.as_deref(), ox, oy);
                }
            }

            if matches!(self.mode, SelectionMode::Smart | SelectionMode::Text) {
                let (drag_range, drag_char_range, sel_words) = self.active_text_highlights();
                if let Some(cr) = drag_char_range {
                    for wi in cr.first.word_index..=cr.last.word_index.min(self.hits.len().saturating_sub(1)) {
                        let w = &self.hits[wi].word;
                        let (f, l) = character_indices(cr, wi, w);
                        let r = selected_bounds(w, f, l).to_rect_i32();
                        if r.inflate(2, 2).intersects(clip) {
                            draw_highlight_box(mem_dc, r, ox, oy);
                        }
                    }
                } else if let Some((lo, hi)) = drag_range {
                    for wi in lo..=hi.min(self.hits.len().saturating_sub(1)) {
                        let r = self.hits[wi].word.bounds.to_rect_i32();
                        if r.inflate(2, 2).intersects(clip) {
                            draw_highlight_box(mem_dc, r, ox, oy);
                        }
                    }
                } else if let Some(words) = sel_words {
                    for &wi in words {
                        if wi < self.hits.len() {
                            let r = self.hits[wi].word.bounds.to_rect_i32();
                            if r.inflate(2, 2).intersects(clip) {
                                draw_highlight_box(mem_dc, r, ox, oy);
                            }
                        }
                    }
                }

                for focus_wi in [self.hover_word, if self.focused_word != self.hover_word { self.focused_word } else { None }] {
                    if let Some(wi) = focus_wi {
                        if wi < self.hits.len() {
                            let b = self.focus_box_for_word(wi);
                            if b.inflate(2, 2).intersects(clip) {
                                draw_focus_rect(mem_dc, b, ox, oy);
                            }
                        }
                    }
                }
            }

            if self.mode == SelectionMode::Smart && !self.qr_targets.is_empty() {
                SelectObject(src_dc, self.frame_dib.into());
                let edge_pen = CreatePen(PS_SOLID, 5, COLORREF(rgb(20, 26, 41)));
                let border_pen = CreatePen(PS_SOLID, 2, COLORREF(rgb(104, 218, 255)));
                let active_pen = CreatePen(PS_SOLID, 2, COLORREF(rgb(255, 255, 255)));
                let hollow = windows::Win32::Graphics::Gdi::GetStockObject(
                    windows::Win32::Graphics::Gdi::HOLLOW_BRUSH,
                );
                let old_br = SelectObject(mem_dc, hollow);
                for (qi, qr) in self.qr_targets.iter().enumerate() {
                    if !qr.bounds.inflate(6, 6).intersects(clip) {
                        continue;
                    }
                    let _ = BitBlt(
                        mem_dc,
                        qr.bounds.x + ox,
                        qr.bounds.y + oy,
                        qr.bounds.width,
                        qr.bounds.height,
                        Some(src_dc),
                        qr.bounds.x,
                        qr.bounds.y,
                        SRCCOPY,
                    );
                    let is_active = self.hover_qr == Some(qi)
                        || self.selection.as_ref().and_then(|s| s.qr_code.as_ref()) == Some(qr);
                    let old_p = SelectObject(mem_dc, edge_pen.into());
                    let _ = Rectangle(mem_dc, qr.bounds.left() + ox, qr.bounds.top() + oy, qr.bounds.right() + ox, qr.bounds.bottom() + oy);
                    SelectObject(mem_dc, if is_active { active_pen.into() } else { border_pen.into() });
                    let _ = Rectangle(mem_dc, qr.bounds.left() + ox, qr.bounds.top() + oy, qr.bounds.right() + ox, qr.bounds.bottom() + oy);
                    SelectObject(mem_dc, old_p);
                }
                SelectObject(mem_dc, old_br);
                let _ = DeleteObject(edge_pen.into());
                let _ = DeleteObject(border_pen.into());
                let _ = DeleteObject(active_pen.into());
            }

            if self.dragging && self.active_handle.is_none() {
                if let (Some(start), Some(&end)) = (self.start, self.drawing.last()) {
                    if !is_tap(start, end) {
                        let area_drag = self.mode == SelectionMode::Rectangle
                            || (self.mode == SelectionMode::Smart && self.drag_group.is_none())
                            || (matches!(self.mode, SelectionMode::Smart | SelectionMode::Text)
                                && self.drag_group.is_some()
                                && self.find_word_at(end, true).is_none());
                        if area_drag {
                            let r = rect_between(start, end, self.width, self.height);
                            draw_outline(mem_dc, r, None, ox, oy);
                        }
                    }
                    if self.mode == SelectionMode::Lasso && self.drawing.len() > 1 {
                        let pen = CreatePen(PS_DASH, 2, COLORREF(rgb(255, 255, 255)));
                        let old_p = SelectObject(mem_dc, pen.into());
                        let _ = SetBkMode(mem_dc, TRANSPARENT);
                        let _ = MoveToEx(mem_dc, self.drawing[0].x + ox, self.drawing[0].y + oy, None);
                        for p in &self.drawing[1..] {
                            let _ = LineTo(mem_dc, p.x + ox, p.y + oy);
                        }
                        SelectObject(mem_dc, old_p);
                        let _ = DeleteObject(pen.into());
                    }
                }
            }

            self.draw_panel_and_buttons(mem_dc, self.toolbar_rect, &self.toolbar_buttons, ox, oy, None, true);
            if !self.action_panel_rect.is_empty() {
                self.draw_panel_and_buttons(mem_dc, self.action_panel_rect, &self.action_buttons, ox, oy, None, false);
            }
            if !self.qr_panel_rect.is_empty() {
                let qr_text = self.selection.as_ref().and_then(|s| s.qr_code.as_ref()).map(|q| {
                    parse_code_payload(&q.text, q.format).preview_text()
                });
                self.draw_panel_and_buttons(mem_dc, self.qr_panel_rect, &self.qr_buttons, ox, oy, qr_text.as_deref(), false);
            }

            let _ = BitBlt(hdc, clip.x, clip.y, clip.width, clip.height, Some(mem_dc), 0, 0, SRCCOPY);

            SelectObject(src_dc, old_src);
            let _ = DeleteDC(src_dc);
            SelectObject(mem_dc, old_back);
            let _ = DeleteObject(back_bmp.into());
            let _ = DeleteDC(mem_dc);
        }
    }

    fn draw_panel_and_buttons(
        &self,
        hdc: HDC,
        panel: RectI,
        buttons: &[UiButton],
        ox: i32,
        oy: i32,
        qr_preview: Option<&str>,
        is_toolbar: bool,
    ) {
        if panel.is_empty() { return; }
        let radius = self.s(10).max(6);
        let btn_radius = self.s(7).max(4);
        unsafe {
            let bg = CreateSolidBrush(COLORREF(rgb(28, 34, 50)));
            let border = CreatePen(PS_SOLID, 1, COLORREF(rgb(53, 65, 81)));
            let old_b = SelectObject(hdc, bg.into());
            let old_p = SelectObject(hdc, border.into());
            let _ = RoundRect(hdc, panel.left() + ox, panel.top() + oy, panel.right() + ox, panel.bottom() + oy, radius, radius);
            SelectObject(hdc, old_b);
            SelectObject(hdc, old_p);
            let _ = DeleteObject(bg.into());
            let _ = DeleteObject(border.into());

            let _ = SetBkMode(hdc, TRANSPARENT);
            let _ = SetTextColor(hdc, COLORREF(rgb(242, 246, 252)));

            if let Some(txt) = qr_preview {
                let pad = self.s(8);
                let box_r = RECT {
                    left: panel.left() + pad + ox,
                    top: panel.top() + pad + oy,
                    right: panel.right() - pad + ox,
                    bottom: panel.top() + self.s(64) + oy,
                };
                let preview_bg = CreateSolidBrush(COLORREF(rgb(20, 26, 41)));
                let _ = FillRect(hdc, &box_r, preview_bg);
                let _ = DeleteObject(preview_bg.into());
                let old_f = SelectObject(hdc, self.font_small.into());
                let inset_x = self.s(6);
                let inset_y = self.s(4);
                let mut tr = RECT { left: box_r.left + inset_x, top: box_r.top + inset_y, right: box_r.right - inset_x, bottom: box_r.bottom - inset_y };
                let mut wide = to_wide(txt);
                let wlen = wide.len().saturating_sub(1);
                let _ = DrawTextW(hdc, &mut wide[..wlen], &mut tr, DT_LEFT | DT_WORDBREAK | DT_END_ELLIPSIS);
                SelectObject(hdc, old_f);
            }

            let scanning_crop = self.selection.as_ref().is_some_and(|s| !s.text_ready);
            let old_f = SelectObject(hdc, self.font_ui.into());
            for btn in buttons {
                let active_mode = matches!(
                    (btn.action, self.mode),
                    (ButtonAction::ModeSmart, SelectionMode::Smart)
                        | (ButtonAction::ModeText, SelectionMode::Text)
                        | (ButtonAction::ModeRect, SelectionMode::Rectangle)
                        | (ButtonAction::ModeLasso, SelectionMode::Lasso)
                        | (ButtonAction::ModeEyedropper, SelectionMode::Eyedropper)
                );
                let enabled = self.is_action_enabled(btn.action);
                let copied = self.copied_feedback == Some(btn.action);
                let hovered = enabled && self.hover_btn == Some(btn.action);
                let (color, border_color, text_color) = if copied {
                    (rgb(38, 134, 88), rgb(78, 186, 132), rgb(255, 255, 255))
                } else if !enabled {
                    (rgb(32, 40, 56), rgb(48, 59, 78), rgb(116, 129, 150))
                } else if active_mode {
                    (rgb(67, 112, 196), rgb(96, 140, 220), rgb(242, 246, 252))
                } else if hovered {
                    (rgb(64, 88, 138), rgb(96, 126, 182), rgb(242, 246, 252))
                } else {
                    (rgb(51, 70, 111), rgb(82, 108, 160), rgb(242, 246, 252))
                };
                let b_brush = CreateSolidBrush(COLORREF(color));
                let b_pen = CreatePen(PS_SOLID, 1, COLORREF(border_color));
                let ob = SelectObject(hdc, b_brush.into());
                let op = SelectObject(hdc, b_pen.into());
                let _ = RoundRect(hdc, btn.rect.left() + ox, btn.rect.top() + oy, btn.rect.right() + ox, btn.rect.bottom() + oy, btn_radius, btn_radius);
                SelectObject(hdc, ob);
                SelectObject(hdc, op);
                let _ = DeleteObject(b_brush.into());
                let _ = DeleteObject(b_pen.into());

                let label = if copied {
                    "Copied!"
                } else if scanning_crop && btn.action == ButtonAction::CopyText {
                    "Scanning…"
                } else {
                    btn.label.as_str()
                };
                let _ = SetTextColor(hdc, COLORREF(text_color));
                let mut tr = RECT {
                    left: btn.rect.left() + ox,
                    top: btn.rect.top() + oy,
                    right: btn.rect.right() + ox,
                    bottom: btn.rect.bottom() + oy,
                };
                let mut wide = to_wide(label);
                let wlen = wide.len().saturating_sub(1);
                let _ = DrawTextW(hdc, &mut wide[..wlen], &mut tr, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
            }

            if is_toolbar && self.ocr_scanning {
                if let Some(last_btn) = buttons.last() {
                    let sx = last_btn.rect.right() + self.s(8) + ox;
                    let ex = panel.right() - self.s(8) + ox;
                    if ex > sx + self.s(20) {
                        SelectObject(hdc, self.font_small.into());
                        let _ = SetTextColor(hdc, COLORREF(rgb(156, 195, 255)));
                        let mut tr = RECT {
                            left: sx,
                            top: panel.top() + oy,
                            right: ex,
                            bottom: panel.bottom() + oy,
                        };
                        let mut wide = to_wide("Scanning…");
                        let wlen = wide.len().saturating_sub(1);
                        let _ = DrawTextW(hdc, &mut wide[..wlen], &mut tr, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
                    }
                }
            }
            SelectObject(hdc, old_f);
        }
    }
}

impl Drop for SurfaceState {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
        unsafe {
            let _ = DeleteObject(self.frame_dib.into());
            let _ = DeleteObject(self.shaded_dib.into());
            let _ = DeleteObject(self.font_ui.into());
            let _ = DeleteObject(self.font_small.into());
        }
    }
}

pub fn open_overlays(frames: Vec<MonitorFrame>, settings: &AppSettings, host_hwnd: HWND) -> Vec<HWND> {
    register_class();
    let shared_cancel = Arc::new(AtomicBool::new(false));
    let mut hwnds = Vec::with_capacity(frames.len());
    let mut ocr_jobs: Vec<(isize, Arc<RawBgraImage>, Option<PointI>)> = Vec::with_capacity(frames.len());

    for frame in frames {
        let bounds = frame.monitor.bounds;
        let state = Box::new(SurfaceState::new(frame, settings.clone(), host_hwnd, shared_cancel.clone()));
        let frame_arc = state.frame.clone();
        let w = state.width;
        let h_px = state.height;
        let ptr = Box::into_raw(state);
        let class_w = to_wide(OVERLAY_CLASS);
        let title_w = to_wide("Screen to Search surface");
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOPMOST,
                PCWSTR(class_w.as_ptr()),
                PCWSTR(title_w.as_ptr()),
                WS_POPUP,
                bounds.x,
                bounds.y,
                bounds.width,
                bounds.height,
                Some(host_hwnd),
                None,
                GetModuleHandleW(None).ok().map(Into::into),
                Some(ptr as *const _),
            )
        };
        if let Ok(h) = hwnd {
            if !h.is_invalid() {
                let show_cmd = if hwnds.is_empty() { SW_SHOW } else { SW_SHOWNOACTIVATE };
                unsafe {
                    let _ = ShowWindow(h, show_cmd);
                    let _ = SetTimer(Some(h), ANIM_TIMER_ID, 16, None);
                }
                let focus = unsafe {
                    let mut pt = POINT::default();
                    if GetCursorPos(&mut pt).is_ok() && ScreenToClient(h, &mut pt).as_bool() {
                        let p = PointI::new(pt.x, pt.y);
                        if RectI::new(0, 0, w, h_px).contains_pt(p.x, p.y) { Some(p) } else { None }
                    } else {
                        None
                    }
                };
                spawn_qr_scan(h, frame_arc.clone(), shared_cancel.clone());
                ocr_jobs.push((h.0 as isize, frame_arc, focus));
                hwnds.push(h);
            } else {
                unsafe { drop(Box::from_raw(ptr)); }
            }
        } else {
            unsafe { drop(Box::from_raw(ptr)); }
        }
    }

    if !ocr_jobs.is_empty() {
        let cancel = shared_cancel.clone();
        std::thread::spawn(move || {
            let opts = OcrOptions { max_side: 2048, include_characters: true, ..Default::default() };
            for (hwnd_raw, img, focus) in ocr_jobs {
                if cancel.load(Ordering::Relaxed) {
                    break;
                }
                let mut on_partial = |doc: OcrDocument| {
                    let boxed = Box::new(doc);
                    unsafe {
                        let _ = PostMessageW(
                            Some(HWND(hwnd_raw as *mut _)),
                            WM_APP_OCR_PARTIAL,
                            WPARAM(0),
                            LPARAM(Box::into_raw(boxed) as isize),
                        );
                    }
                };
                let doc = match worker::recognize_raw(&img, opts, focus, Some(&mut on_partial), &cancel) {
                    Ok(out) => out.document,
                    Err(_) => OcrDocument::default(),
                };
                if !cancel.load(Ordering::Relaxed) {
                    let boxed = Box::new(doc);
                    unsafe {
                        let _ = PostMessageW(
                            Some(HWND(hwnd_raw as *mut _)),
                            WM_APP_OCR_FINAL,
                            WPARAM(0),
                            LPARAM(Box::into_raw(boxed) as isize),
                        );
                    }
                }
            }
        });
    }

    activate_overlays(&hwnds);
    hwnds
}

fn activate_overlays(hwnds: &[HWND]) {
    let Some(&first) = hwnds.first() else { return };
    unsafe {
        let _ = SetForegroundWindow(first);
        if GetForegroundWindow() != first {
            let fg = GetForegroundWindow();
            let cur_tid = GetCurrentThreadId();
            let fg_tid = if !fg.is_invalid() {
                GetWindowThreadProcessId(fg, None)
            } else {
                0
            };
            let attached = fg_tid != 0
                && fg_tid != cur_tid
                && AttachThreadInput(cur_tid, fg_tid, true).as_bool();
            let _ = BringWindowToTop(first);
            let _ = SetForegroundWindow(first);
            let _ = SetActiveWindow(first);
            let _ = SetFocus(Some(first));
            if attached {
                let _ = AttachThreadInput(cur_tid, fg_tid, false);
            }
        }
        if GetForegroundWindow() != first {
            let alt_held = (GetAsyncKeyState(VK_MENU.0 as i32) as u16 & 0x8000) != 0;
            if !alt_held {
                let alt_down = INPUT {
                    r#type: INPUT_KEYBOARD,
                    Anonymous: INPUT_0 {
                        ki: KEYBDINPUT {
                            wVk: VK_MENU,
                            dwFlags: KEYEVENTF_EXTENDEDKEY,
                            ..Default::default()
                        },
                    },
                };
                let alt_up = INPUT {
                    r#type: INPUT_KEYBOARD,
                    Anonymous: INPUT_0 {
                        ki: KEYBDINPUT {
                            wVk: VK_MENU,
                            dwFlags: KEYEVENTF_EXTENDEDKEY | KEYEVENTF_KEYUP,
                            ..Default::default()
                        },
                    },
                };
                let _ = SendInput(&[alt_down], std::mem::size_of::<INPUT>() as i32);
                std::thread::sleep(std::time::Duration::from_millis(15));
                let _ = BringWindowToTop(first);
                let _ = SetForegroundWindow(first);
                let _ = SetActiveWindow(first);
                let _ = SetFocus(Some(first));
                let _ = SendInput(&[alt_up], std::mem::size_of::<INPUT>() as i32);
            } else {
                let _ = BringWindowToTop(first);
                let _ = SetForegroundWindow(first);
                let _ = SetActiveWindow(first);
                let _ = SetFocus(Some(first));
            }
        }

        for (i, &h) in hwnds.iter().enumerate() {
            let flags = if i == 0 {
                SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW | SWP_NOOWNERZORDER
            } else {
                SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW | SWP_NOOWNERZORDER | SWP_NOACTIVATE
            };
            let _ = SetWindowPos(h, Some(HWND_TOPMOST), 0, 0, 0, 0, flags);
        }
        let _ = SetFocus(Some(first));
    }
}

pub fn close_overlays(hwnds: &mut Vec<HWND>) {
    for h in hwnds.drain(..) {
        unsafe { let _ = DestroyWindow(h); }
    }
}

fn spawn_qr_scan(hwnd: HWND, img: Arc<RawBgraImage>, cancel: Arc<AtomicBool>) {
    let hwnd_raw = hwnd.0 as isize;
    std::thread::spawn(move || {
        if cancel.load(Ordering::Relaxed) { return; }
        let codes = sts_core::qr::find_qr_codes_bgra(&img.data, img.width, img.height, img.stride);
        if !cancel.load(Ordering::Relaxed) {
            let boxed = Box::new(codes);
            unsafe {
                let _ = PostMessageW(
                    Some(HWND(hwnd_raw as *mut _)),
                    WM_APP_QR_READY,
                    WPARAM(0),
                    LPARAM(Box::into_raw(boxed) as isize),
                );
            }
        }
    });
}

fn register_class() {
    static REGISTERED: std::sync::Once = std::sync::Once::new();
    REGISTERED.call_once(|| unsafe {
        let class_w = to_wide(OVERLAY_CLASS);
        let wc = WNDCLASSW {
            style: CS_DBLCLKS,
            lpfnWndProc: Some(overlay_wnd_proc),
            hInstance: GetModuleHandleW(None).unwrap_or_default().into(),
            hCursor: LoadCursorW(None, IDC_CROSS).unwrap_or_default(),
            lpszClassName: PCWSTR(class_w.as_ptr()),
            ..Default::default()
        };
        let _ = RegisterClassW(&wc);
    });
}

fn apply_resize(origin: RectI, handle: ResizeHandle, start: PointI, cur: PointI, w: i32, h: i32) -> RectI {
    let dx = cur.x - start.x;
    let dy = cur.y - start.y;
    let mut l = origin.left();
    let mut t = origin.top();
    let mut r = origin.right();
    let mut b = origin.bottom();
    match handle {
        ResizeHandle::Move => {
            let nl = (l + dx).clamp(0, (w - origin.width).max(0));
            let nt = (t + dy).clamp(0, (h - origin.height).max(0));
            return RectI::new(nl, nt, origin.width, origin.height);
        }
        ResizeHandle::Nw => { l += dx; t += dy; }
        ResizeHandle::N => { t += dy; }
        ResizeHandle::Ne => { r += dx; t += dy; }
        ResizeHandle::E => { r += dx; }
        ResizeHandle::Se => { r += dx; b += dy; }
        ResizeHandle::S => { b += dy; }
        ResizeHandle::Sw => { l += dx; b += dy; }
        ResizeHandle::W => { l += dx; }
    }
    let (l2, r2) = if l <= r { (l, r) } else { (r, l) };
    let (t2, b2) = if t <= b { (t, b) } else { (b, t) };
    RectI::from_ltrb(l2.clamp(0, w), t2.clamp(0, h), r2.clamp(0, w), b2.clamp(0, h))
}

unsafe extern "system" fn overlay_wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if msg == windows::Win32::UI::WindowsAndMessaging::WM_NCCREATE {
        let cs = unsafe { &*(lparam.0 as *const windows::Win32::UI::WindowsAndMessaging::CREATESTRUCTW) };
        let ptr = cs.lpCreateParams as *mut SurfaceState;
        if !ptr.is_null() {
            unsafe {
                (*ptr).hwnd = hwnd;
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, ptr as isize);
            }
        }
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }

    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut SurfaceState };
    if ptr.is_null() {
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    let st = unsafe { &mut *ptr };

    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            if st.paint_d2d() {
                unsafe { let _ = ValidateRect(Some(hwnd), None); }
            } else {
                let mut ps = PAINTSTRUCT::default();
                let hdc = unsafe { BeginPaint(hwnd, &mut ps) };
                st.paint(hdc, ps.rcPaint);
                unsafe { let _ = EndPaint(hwnd, &ps); }
            }
            LRESULT(0)
        }
        WM_SETCURSOR => {
            let id = if st.hover_btn.is_some()
                || st.hover_qr.is_some()
                || st.hover_word.is_some()
                || st.hover_line.is_some()
            {
                IDC_HAND
            } else if let Some(h) = st.active_handle.or(st.hover_handle) {
                match h {
                    ResizeHandle::Nw | ResizeHandle::Se => IDC_SIZENWSE,
                    ResizeHandle::Ne | ResizeHandle::Sw => IDC_SIZENESW,
                    ResizeHandle::N | ResizeHandle::S => IDC_SIZENS,
                    ResizeHandle::E | ResizeHandle::W => IDC_SIZEWE,
                    ResizeHandle::Move => IDC_SIZEALL,
                }
            } else {
                IDC_CROSS
            };
            unsafe {
                if let Ok(c) = LoadCursorW(None, id) {
                    let _: HCURSOR = SetCursor(Some(c));
                }
            }
            LRESULT(1)
        }
        WM_RBUTTONUP => {
            if st.selection.is_some() {
                st.clear_selection();
            } else {
                st.close_all();
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let pt = lparam_point(lparam);
            st.cursor_pos = Some(st.clamp(pt));
            if let Some(act) = st.hit_test_button(pt) {
                st.execute_action(act);
                return LRESULT(0);
            }
            if st.point_in_ui_panel(pt) {
                return LRESULT(0);
            }
            unsafe {
                if GetForegroundWindow() != hwnd {
                    let _ = SetForegroundWindow(hwnd);
                }
                let _ = SetFocus(Some(hwnd));
            }
            if st.mode == SelectionMode::Eyedropper {
                let shift = unsafe { (GetKeyState(0x10) as u16 & 0x8000) != 0 };
                st.pick_eyedropper_color(st.clamp(pt), shift);
                return LRESULT(0);
            }
            // Check rectangle resize/move handles before starting a new selection
            if let Some(handle) = st.hit_test_resize_handle(pt) {
                st.active_handle = Some(handle);
                st.resize_origin = st.selection.as_ref().unwrap().bounds;
                st.start = Some(st.clamp(pt));
                st.dragging = true;
                unsafe { let _ = SetCapture(hwnd); }
                st.invalidate_all();
                return LRESULT(0);
            }

            st.keyboard_anchor = None;
            if matches!(st.mode, SelectionMode::Smart | SelectionMode::Text) {
                st.drag_word_start = st.find_word_at(pt, false);
                st.drag_group = st.find_group_at(pt, st.drag_word_start);
                if let Some(gi) = st.drag_group {
                    if st.drag_word_start.is_none() {
                        st.drag_word_start = st.groups[gi]
                            .word_indices
                            .iter()
                            .copied()
                            .min_by_key(|&i| {
                                let r = st.hits[i].word.bounds.to_rect_i32();
                                dist_sq(pt, PointI::new(r.x + r.width / 2, r.y + r.height / 2))
                            });
                    }
                    if let Some(wi) = st.drag_word_start {
                        st.focused_word = Some(wi);
                        st.focused_char = position_at(&st.hits, wi, pt).character_index;
                    }
                } else {
                    st.drag_word_start = None;
                }
            }
            let clamped = st.clamp(pt);
            st.start = Some(clamped);
            st.drawing.clear();
            st.drawing.push(clamped);
            st.dragging = true;
            unsafe { let _ = SetCapture(hwnd); }
            st.invalidate_all();
            LRESULT(0)
        }
        WM_LBUTTONDBLCLK => {
            let pt = lparam_point(lparam);
            if !st.point_in_ui_panel(pt) && matches!(st.mode, SelectionMode::Smart | SelectionMode::Text) {
                let wi = st.find_word_at(pt, false);
                if let Some(gi) = st.find_group_at(pt, wi) {
                    st.dragging = false;
                    st.start = None;
                    st.drawing.clear();
                    unsafe { let _ = ReleaseCapture(); }
                    st.select_group(gi);
                }
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            if !st.mouse_tracking {
                let mut tme = TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                if unsafe { TrackMouseEvent(&mut tme).is_ok() } {
                    st.mouse_tracking = true;
                }
            }
            let pt = lparam_point(lparam);
            let clamped = st.clamp(pt);
            st.cursor_pos = Some(clamped);

            if st.dragging {
                if let (Some(handle), Some(start)) = (st.active_handle, st.start) {
                    let next = apply_resize(st.resize_origin, handle, start, clamped, st.width, st.height);
                    if next.width >= 8 && next.height >= 8 {
                        if let Some(sel) = &mut st.selection {
                            sel.bounds = next;
                        }
                        st.layout_selection_panels();
                        st.invalidate_all();
                    }
                    return LRESULT(0);
                }
                if let Some(&prev) = st.drawing.last() {
                    if dist_sq(prev, clamped) <= 9 {
                        return LRESULT(0);
                    }
                    if st.mode == SelectionMode::Lasso || st.drawing.len() < 2 {
                        st.drawing.push(clamped);
                    } else {
                        *st.drawing.last_mut().unwrap() = clamped;
                    }
                    if st.mode == SelectionMode::Rectangle || (st.mode == SelectionMode::Smart && st.drag_group.is_none()) {
                        if let Some(s) = st.start {
                            let r1 = rect_between(s, prev, st.width, st.height).inflate(8, 8);
                            let r2 = rect_between(s, clamped, st.width, st.height).inflate(8, 8);
                            st.invalidate_rect(r1.union(r2));
                        }
                    } else if st.mode == SelectionMode::Lasso {
                        st.invalidate_rect(rect_between(prev, clamped, st.width, st.height).inflate(8, 8));
                    } else {
                        st.invalidate_all();
                    }
                }
                return LRESULT(0);
            }

            let btn = st.hit_test_button(pt);
            if btn != st.hover_btn {
                st.hover_btn = btn;
                st.invalidate_rect(st.toolbar_rect);
                st.invalidate_rect(st.action_panel_rect);
                st.invalidate_rect(st.qr_panel_rect);
            }
            let hh = if btn.is_none() { st.hit_test_resize_handle(pt) } else { None };
            if hh != st.hover_handle {
                st.hover_handle = hh;
            }
            let qr = if btn.is_none() && hh.is_none() { st.find_qr_at(pt) } else { None };
            let text_mode = btn.is_none()
                && hh.is_none()
                && qr.is_none()
                && matches!(st.mode, SelectionMode::Smart | SelectionMode::Text);
            let hw = if text_mode { st.find_word_at(pt, false) } else { None };
            let hl = if text_mode { st.find_group_at(pt, hw) } else { None };
            let hc = if st.mode == SelectionMode::Text {
                hw.map(|wi| position_at(&st.hits, wi, pt))
            } else {
                None
            };
            if hw != st.hover_word || hl != st.hover_line || qr != st.hover_qr || hc != st.hover_char {
                let old_w = st.hover_word;
                let old_q = st.hover_qr;
                st.hover_word = hw;
                st.hover_line = hl;
                st.hover_qr = qr;
                st.hover_char = hc;
                for wi in [old_w, hw].into_iter().flatten() {
                    if wi < st.hits.len() {
                        st.invalidate_rect(st.hits[wi].word.bounds.to_rect_i32().inflate(4, 4));
                    }
                }
                for qi in [old_q, qr].into_iter().flatten() {
                    if qi < st.qr_targets.len() {
                        st.invalidate_rect(st.qr_targets[qi].bounds.inflate(6, 6));
                    }
                }
            }
            if st.show_loupe_now() {
                st.invalidate_all();
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            if !st.dragging {
                return LRESULT(0);
            }
            unsafe { let _ = ReleaseCapture(); }
            st.dragging = false;
            let shift_held = unsafe { (GetKeyState(0x10) as u16 & 0x8000) != 0 };
            let end = st.clamp(lparam_point(lparam));

            if st.active_handle.take().is_some() {
                st.start = None;
                if let Some(bounds) = st.selection.as_ref().map(|s| s.bounds) {
                    if bounds.width >= 8 && bounds.height >= 8 {
                        st.select_shape(bounds, None, false);
                    }
                }
                st.invalidate_all();
                return LRESULT(0);
            }

            let mut made_selection = false;
            if let Some(start) = st.start {
                if is_tap(start, end) {
                    if let Some(qi) = st.find_qr_at(start) {
                        st.select_qr(qi);
                        made_selection = true;
                    } else if matches!(st.mode, SelectionMode::Smart | SelectionMode::Text) && st.drag_group.is_some() {
                        st.select_at_point(st.drag_group.unwrap(), st.drag_word_start, start);
                        made_selection = true;
                    } else if matches!(st.mode, SelectionMode::Smart | SelectionMode::Text) {
                        st.recognize_at_point(end);
                    }
                } else if matches!(st.mode, SelectionMode::Smart | SelectionMode::Text) && st.drag_group.is_some() {
                    if let (Some(ws), Some(we)) = (st.drag_word_start, st.find_word_at(end, true)) {
                        if st.mode == SelectionMode::Smart {
                            st.focused_word = Some(we);
                            st.focused_char = position_at(&st.hits, we, end).character_index;
                            st.select_words(ws, we);
                        } else {
                            let first = position_at(&st.hits, ws, start);
                            let last = position_at(&st.hits, we, end);
                            st.focused_word = Some(last.word_index);
                            st.focused_char = last.character_index;
                            st.keyboard_anchor = Some(first);
                            st.select_characters(OcrTextRange::between(first, last));
                        }
                        made_selection = true;
                    } else {
                        let bounds = rect_between(start, end, st.width, st.height);
                        let words = words_inside(&st.hits, bounds);
                        if !words.is_empty() {
                            st.select_spatial_words(bounds, &words);
                            made_selection = true;
                        } else if st.mode == SelectionMode::Smart {
                            st.select_shape(bounds, None, true);
                            made_selection = true;
                        }
                    }
                } else if st.mode == SelectionMode::Smart {
                    let bounds = rect_between(start, end, st.width, st.height);
                    if bounds.width >= 8 && bounds.height >= 8 {
                        let words = words_inside(&st.hits, bounds);
                        if !words.is_empty() {
                            st.select_spatial_words(bounds, &words);
                        } else {
                            st.select_shape(bounds, None, true);
                        }
                        made_selection = true;
                    } else {
                        st.recognize_at_point(end);
                    }
                } else if st.mode == SelectionMode::Rectangle {
                    st.select_shape(rect_between(start, end, st.width, st.height), None, false);
                    made_selection = true;
                } else if st.mode == SelectionMode::Lasso {
                    st.drawing.push(end);
                    let poly = st.drawing.clone();
                    let bounds = lasso_bounds(&poly, st.width, st.height);
                    st.select_shape(bounds, Some(poly), false);
                    made_selection = true;
                }
            }
            st.start = None;
            st.drawing.clear();
            st.drag_word_start = None;
            st.drag_group = None;
            if made_selection {
                st.maybe_quick_copy(shift_held);
            }
            st.invalidate_all();
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            st.mouse_tracking = false;
            st.cursor_pos = None;
            st.hover_word = None;
            st.hover_line = None;
            st.hover_char = None;
            st.hover_qr = None;
            st.hover_btn = None;
            st.hover_handle = None;
            st.invalidate_all();
            LRESULT(0)
        }
        WM_TIMER => {
            if wparam.0 == ANIM_TIMER_ID {
                let elapsed = st.opened_at.elapsed().as_secs_f32();
                let t = (elapsed / 0.12).clamp(0.0, 1.0);
                // Ease-out cubic
                let eased = 1.0 - (1.0 - t).powi(3);
                st.scrim_alpha = 0.42 * eased;
                if t >= 1.0 {
                    unsafe { let _ = KillTimer(Some(hwnd), ANIM_TIMER_ID); }
                }
                st.invalidate_all();
            } else if wparam.0 == COPIED_CLOSE_TIMER_ID {
                unsafe { let _ = KillTimer(Some(hwnd), COPIED_CLOSE_TIMER_ID); }
                st.close_all();
            }
            LRESULT(0)
        }
        WM_SYSKEYDOWN | WM_SYSKEYUP => {
            if msg == WM_SYSKEYDOWN && wparam.0 as u32 == 0x1B {
                st.close_all();
                return LRESULT(0);
            }
            if wparam.0 as u16 == VK_MENU.0 {
                st.invalidate_all();
                return LRESULT(0);
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_KEYDOWN => {
            let vk = wparam.0 as u32;
            let ctrl = unsafe { (GetKeyState(0x11) as u16 & 0x8000) != 0 };
            let shift = unsafe { (GetKeyState(0x10) as u16 & 0x8000) != 0 };
            match vk {
                0x1B => st.close_all(), // Esc
                0x43 if ctrl => {
                    if let Some(sel) = &st.selection {
                        if sel.qr_code.is_some() {
                            st.execute_action(ButtonAction::CopyQrContents);
                        } else if sel.text_ready && !sel.text.trim().is_empty() {
                            st.execute_action(ButtonAction::CopyText);
                        } else {
                            st.execute_action(ButtonAction::CopyImage);
                        }
                    }
                }
                0x53 if ctrl => st.execute_action(ButtonAction::SaveImage), // Ctrl+S
                0x5A if ctrl => st.undo(), // Ctrl+Z
                0x5A => {
                    st.loupe_pinned = !st.loupe_pinned;
                    st.invalidate_all();
                } // Z toggles magnifying loupe
                0x50 => st.execute_action(ButtonAction::PinImage), // P pins selection
                0x2E | 0x08 => st.clear_selection(), // Delete / Backspace
                0x41 => st.set_mode(SelectionMode::Smart), // A
                0x54 => st.set_mode(SelectionMode::Text), // T
                0x52 => st.set_mode(SelectionMode::Rectangle), // R
                0x4C => st.set_mode(SelectionMode::Lasso), // L
                0x45 => st.set_mode(SelectionMode::Eyedropper), // E
                0x51 if st.mode == SelectionMode::Smart && !st.qr_targets.is_empty() => {
                    let cur = st.selection.as_ref().and_then(|s| s.qr_code.as_ref())
                        .and_then(|q| st.qr_targets.iter().position(|t| t == q));
                    let next = cur.map_or(0, |i| (i + 1) % st.qr_targets.len());
                    st.select_qr(next);
                }
                0x25..=0x28 if matches!(st.mode, SelectionMode::Smart | SelectionMode::Text) && !st.hits.is_empty() => {
                    let step = if vk == 0x25 || vk == 0x26 { -1 } else { 1 };
                    let old_pos = match st.focused_word {
                        Some(w) => OcrTextPosition { word_index: w, character_index: st.focused_char },
                        None => OcrTextPosition { word_index: 0, character_index: 0 },
                    };
                    let next = if st.focused_word.is_none() {
                        old_pos
                    } else if st.mode == SelectionMode::Text && (vk == 0x25 || vk == 0x27) {
                        move_character(&st.hits, old_pos, step)
                    } else {
                        let wi = (old_pos.word_index as i32 + step).clamp(0, st.hits.len() as i32 - 1) as usize;
                        OcrTextPosition {
                            word_index: wi,
                            character_index: st.focused_char.min(character_count(&st.hits[wi].word) - 1),
                        }
                    };
                    st.focused_word = Some(next.word_index);
                    st.focused_char = next.character_index;
                    if shift && st.mode == SelectionMode::Text {
                        let anchor = *st.keyboard_anchor.get_or_insert(old_pos);
                        st.select_characters(OcrTextRange::between(anchor, next));
                    } else if shift {
                        if let Some(first_w) = st.selection.as_ref().and_then(|s| s.first_word) {
                            st.select_words(first_w, next.word_index);
                        }
                    } else {
                        st.keyboard_anchor = None;
                    }
                    st.invalidate_all();
                }
                0x0D | 0x20 if matches!(st.mode, SelectionMode::Smart | SelectionMode::Text) => {
                    if let Some(fw) = st.focused_word {
                        if st.mode == SelectionMode::Text {
                            let pos = OcrTextPosition { word_index: fw, character_index: st.focused_char };
                            st.keyboard_anchor = Some(pos);
                            st.select_characters(OcrTextRange::between(pos, pos));
                        } else {
                            st.select_words(fw, fw);
                        }
                    }
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_APP_QR_READY => {
            let codes = unsafe { Box::from_raw(lparam.0 as *mut Vec<QrCodeTarget>) };
            st.qr_targets = *codes;
            if st.mode == SelectionMode::Smart && !st.qr_targets.is_empty() {
                st.layout_toolbar();
                st.invalidate_all();
            }
            LRESULT(0)
        }
        WM_APP_OCR_PARTIAL => {
            let doc = unsafe { Box::from_raw(lparam.0 as *mut OcrDocument) };
            if st.selection.is_none() && !st.dragging && !doc.lines.is_empty() {
                st.lines = doc.lines;
                st.rebuild_text_targets();
                st.invalidate_all();
            }
            LRESULT(0)
        }
        WM_APP_OCR_FINAL => {
            let doc = unsafe { Box::from_raw(lparam.0 as *mut OcrDocument) };
            st.ocr_scanning = false;
            st.layout_toolbar();
            if !doc.lines.is_empty() {
                if st.selection.is_none() && !st.dragging {
                    st.lines = doc.lines;
                    st.focused_word = None;
                    st.hover_word = None;
                    st.hover_line = None;
                    st.focused_char = 0;
                    st.keyboard_anchor = None;
                    st.hover_char = None;
                } else {
                    let baseline = OcrDocument { text: String::new(), lines: st.lines.clone() };
                    let mut builder = OcrDocumentBuilder::new(&baseline);
                    builder.add(&doc, RectI::new(0, 0, st.width, st.height));
                    st.lines = builder.build().lines;
                }
                st.rebuild_text_targets();
            }
            st.invalidate_all();
            LRESULT(0)
        }
        WM_APP_CROP_OCR => {
            let msg = unsafe { Box::from_raw(lparam.0 as *mut CropOcrMsg) };
            if msg.version == st.selection_version {
                if let Some(sel) = &mut st.selection {
                    sel.text = msg.text;
                    sel.text_ready = true;
                    sel.entities = detect_entities(&sel.text);
                    if sel.auto_classify && !sel.text.is_empty() {
                        sel.mode = SelectionMode::Text;
                    }
                    st.layout_selection_panels();
                    st.invalidate_all();
                }
            }
            LRESULT(0)
        }
        WM_APP_POINT_OCR => {
            let msg = unsafe { Box::from_raw(lparam.0 as *mut PointOcrMsg) };
            if msg.version == st.selection_version {
                let baseline = OcrDocument { text: String::new(), lines: st.lines.clone() };
                let mut builder = OcrDocumentBuilder::new(&baseline);
                builder.add(&msg.doc, msg.area);
                st.lines = builder.build().lines;
                st.rebuild_text_targets();
                let wi = st.find_word_at(msg.point, false);
                if let Some(gi) = st.find_group_at(msg.point, wi) {
                    let chosen = wi.or_else(|| {
                        st.groups[gi].word_indices.iter().copied().min_by_key(|&i| {
                            let r = st.hits[i].word.bounds.to_rect_i32();
                            dist_sq(msg.point, PointI::new(r.x + r.width / 2, r.y + r.height / 2))
                        })
                    });
                    st.select_at_point(gi, chosen, msg.point);
                }
                st.invalidate_all();
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            unsafe {
                let _ = KillTimer(Some(hwnd), ANIM_TIMER_ID);
                let _ = KillTimer(Some(hwnd), COPIED_CLOSE_TIMER_ID);
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                drop(Box::from_raw(ptr));
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn scale_document(doc: &mut OcrDocument, factor: f64) {
    for line in &mut doc.lines {
        line.bounds = PixelBounds::new(
            line.bounds.x * factor,
            line.bounds.y * factor,
            line.bounds.width * factor,
            line.bounds.height * factor,
        );
        for word in &mut line.words {
            word.bounds = PixelBounds::new(
                word.bounds.x * factor,
                word.bounds.y * factor,
                word.bounds.width * factor,
                word.bounds.height * factor,
            );
            if let Some(chars) = &mut word.characters {
                for ch in chars {
                    ch.bounds = PixelBounds::new(
                        ch.bounds.x * factor,
                        ch.bounds.y * factor,
                        ch.bounds.width * factor,
                        ch.bounds.height * factor,
                    );
                }
            }
        }
    }
}

fn create_frame_dibs(img: &RawBgraImage) -> (HBITMAP, HBITMAP) {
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
    let mut lut = [0u8; 256];
    for i in 0..256 {
        lut[i] = ((i * 150 + 127) / 255) as u8;
    }

    unsafe {
        let dc = GetDC(None);
        let mut bits1: *mut std::ffi::c_void = ptr::null_mut();
        let mut bits2: *mut std::ffi::c_void = ptr::null_mut();
        let b1 = CreateDIBSection(Some(dc), &bmi, DIB_RGB_COLORS, &mut bits1, None, 0).unwrap();
        let b2 = CreateDIBSection(Some(dc), &bmi, DIB_RGB_COLORS, &mut bits2, None, 0).unwrap();
        let row_bytes = (w as usize) * 4;
        let p1 = bits1 as *mut u8;
        let p2 = bits2 as *mut u8;
        for y in 0..(h as usize) {
            let src = &img.data[y * img.stride..y * img.stride + row_bytes];
            ptr::copy_nonoverlapping(src.as_ptr(), p1.add(y * row_bytes), row_bytes);
            let dst2 = std::slice::from_raw_parts_mut(p2.add(y * row_bytes), row_bytes);
            for i in (0..row_bytes).step_by(4) {
                dst2[i] = lut[src[i] as usize];
                dst2[i + 1] = lut[src[i + 1] as usize];
                dst2[i + 2] = lut[src[i + 2] as usize];
                dst2[i + 3] = 255;
            }
        }
        ReleaseDC(None, dc);
        (b1, b2)
    }
}

fn draw_outline(hdc: HDC, bounds: RectI, poly: Option<&[PointI]>, ox: i32, oy: i32) {
    unsafe {
        let outer = CreatePen(PS_SOLID, 5, COLORREF(rgb(45, 105, 244)));
        let inner = CreatePen(PS_SOLID, 2, COLORREF(rgb(255, 255, 255)));
        let hollow = windows::Win32::Graphics::Gdi::GetStockObject(
            windows::Win32::Graphics::Gdi::HOLLOW_BRUSH,
        );
        let ob = SelectObject(hdc, hollow);
        let op = SelectObject(hdc, outer.into());
        if let Some(p) = poly.filter(|pts| pts.len() >= 3) {
            let pts: Vec<POINT> = p.iter().map(|pt| POINT { x: pt.x + ox, y: pt.y + oy }).collect();
            let _ = Polygon(hdc, &pts);
            SelectObject(hdc, inner.into());
            let _ = Polygon(hdc, &pts);
        } else if !bounds.is_empty() {
            let _ = Rectangle(hdc, bounds.left() + ox, bounds.top() + oy, bounds.right() + ox, bounds.bottom() + oy);
            SelectObject(hdc, inner.into());
            let _ = Rectangle(hdc, bounds.left() + ox, bounds.top() + oy, bounds.right() + ox, bounds.bottom() + oy);
        }
        SelectObject(hdc, op);
        SelectObject(hdc, ob);
        let _ = DeleteObject(outer.into());
        let _ = DeleteObject(inner.into());
    }
}

fn draw_highlight_box(hdc: HDC, r: RectI, ox: i32, oy: i32) {
    unsafe {
        let pen = CreatePen(PS_SOLID, 2, COLORREF(rgb(120, 175, 255)));
        let white = CreatePen(PS_SOLID, 1, COLORREF(rgb(255, 255, 255)));
        let hollow = windows::Win32::Graphics::Gdi::GetStockObject(
            windows::Win32::Graphics::Gdi::HOLLOW_BRUSH,
        );
        let ob = SelectObject(hdc, hollow);
        let op = SelectObject(hdc, pen.into());
        let _ = Rectangle(hdc, r.left() + ox, r.top() + oy, r.right() + ox, r.bottom() + oy);
        SelectObject(hdc, white.into());
        let _ = Rectangle(hdc, r.left() + ox + 1, r.top() + oy + 1, r.right() + ox - 1, r.bottom() + oy - 1);
        SelectObject(hdc, op);
        SelectObject(hdc, ob);
        let _ = DeleteObject(pen.into());
        let _ = DeleteObject(white.into());
    }
}

fn draw_focus_rect(hdc: HDC, r: RectI, ox: i32, oy: i32) {
    unsafe {
        let pen = CreatePen(PS_SOLID, 1, COLORREF(rgb(255, 255, 255)));
        let hollow = windows::Win32::Graphics::Gdi::GetStockObject(
            windows::Win32::Graphics::Gdi::HOLLOW_BRUSH,
        );
        let ob = SelectObject(hdc, hollow);
        let op = SelectObject(hdc, pen.into());
        let _ = Rectangle(hdc, r.left() + ox, r.top() + oy, r.right() + ox, r.bottom() + oy);
        SelectObject(hdc, op);
        SelectObject(hdc, ob);
        let _ = DeleteObject(pen.into());
    }
}

fn create_font(height: i32, weight: i32) -> HFONT {
    let face = to_wide("Segoe UI");
    unsafe {
        CreateFontW(
            -height,
            0,
            0,
            0,
            weight,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            DEFAULT_QUALITY,
            DEFAULT_PITCH.0 as u32,
            PCWSTR(face.as_ptr()),
        )
    }
}

#[inline]
fn scale_px(logical: i32, dpi: u32) -> i32 {
    ((logical as f64 * dpi as f64) / 96.0).round() as i32
}

#[inline]
const fn rgb(r: u8, g: u8, b: u8) -> u32 {
    (r as u32) | ((g as u32) << 8) | ((b as u32) << 16)
}

#[inline]
fn lparam_point(lparam: LPARAM) -> PointI {
    let x = (lparam.0 & 0xFFFF) as i16 as i32;
    let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
    PointI::new(x, y)
}

#[inline]
fn dist_sq(a: PointI, b: PointI) -> i32 {
    let dx = a.x - b.x;
    let dy = a.y - b.y;
    dx * dx + dy * dy
}

#[inline]
fn is_tap(a: PointI, b: PointI) -> bool {
    dist_sq(a, b) < 16
}

fn rect_between(a: PointI, b: PointI, w: i32, h: i32) -> RectI {
    RectI::from_ltrb(a.x.min(b.x), a.y.min(b.y), a.x.max(b.x), a.y.max(b.y))
        .intersect(RectI::new(0, 0, w, h))
}

fn lasso_bounds(pts: &[PointI], w: i32, h: i32) -> RectI {
    if pts.len() < 3 { return RectI::default(); }
    let l = pts.iter().map(|p| p.x).min().unwrap_or(0);
    let t = pts.iter().map(|p| p.y).min().unwrap_or(0);
    let r = pts.iter().map(|p| p.x).max().unwrap_or(0) + 1;
    let b = pts.iter().map(|p| p.y).max().unwrap_or(0) + 1;
    RectI::from_ltrb(l, t, r, b).intersect(RectI::new(0, 0, w, h))
}

#[allow(dead_code)]
fn _keep_imports(_: Option<PixelBounds>, _: Option<OcrWord>, _: Option<fn(HDC, i32, i32, i32, i32) -> i32>) {
    let _ = ExcludeClipRect;
}

#[cfg(test)]
mod overlay_tests {
    use super::*;

    #[test]
    fn resize_handles_and_move_clamp_within_canvas() {
        let orig = RectI::new(100, 100, 200, 120);
        let se = apply_resize(orig, ResizeHandle::Se, PointI::new(300, 220), PointI::new(350, 260), 1920, 1080);
        assert_eq!(se, RectI::new(100, 100, 250, 160));

        let nw = apply_resize(orig, ResizeHandle::Nw, PointI::new(100, 100), PointI::new(80, 70), 1920, 1080);
        assert_eq!(nw, RectI::new(80, 70, 220, 150));

        let moved = apply_resize(orig, ResizeHandle::Move, PointI::new(150, 150), PointI::new(50, 50), 1920, 1080);
        assert_eq!(moved, RectI::new(0, 0, 200, 120));
    }
}

#[cfg(test)]
#[path = "../../../../tools/native_demo.rs"]
mod native_demo;
