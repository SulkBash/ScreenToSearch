use std::collections::HashSet;
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use sts_core::layout::{build_text_groups, group_at, TextGroup};
use sts_core::models::{OcrDocument, OcrLine, OcrWord, PixelBounds, PointI, QrCodeTarget, RawBgraImage, RectI};
use sts_core::ocr::OcrOptions;
use sts_core::selection::{
    character_count, character_indices, flatten, move_character, position_at, selected_bounds,
    slice_range, tap_range, text_between, text_for_indices, text_for_range, word_bounds,
    words_inside, OcrDocumentBuilder, OcrHit, OcrHitIndex, OcrTextPosition, OcrTextRange,
};
use sts_core::settings::{get_web_link, search_url, translate_url, AppSettings};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, CreateDIBSection,
    CreateFontW, CreatePen, CreatePolygonRgn, CreateSolidBrush, DeleteDC, DeleteObject,
    DrawTextW, EndPaint, ExcludeClipRect, FillRect, GetDC, InvalidateRect, LineTo, MoveToEx,
    Polygon, Rectangle, ReleaseDC, RestoreDC, RoundRect, SaveDC, ScreenToClient, SelectClipRgn, SelectObject,
    SetBkMode, SetTextColor, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, CLIP_DEFAULT_PRECIS,
    DEFAULT_CHARSET, DEFAULT_PITCH, DEFAULT_QUALITY, DIB_RGB_COLORS, DT_CENTER, DT_END_ELLIPSIS,
    DT_LEFT, DT_SINGLELINE, DT_VCENTER, DT_WORDBREAK, FW_NORMAL, FW_SEMIBOLD, HBITMAP, HDC, HFONT,
    OUT_DEFAULT_PRECIS, PAINTSTRUCT, PS_DASH, PS_SOLID, SRCCOPY, TRANSPARENT, WINDING,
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
    IDC_HAND, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOSIZE, SWP_SHOWWINDOW, SW_SHOW,
    SW_SHOWNOACTIVATE, WM_DESTROY, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN,
    WM_LBUTTONUP, WM_MOUSEMOVE, WM_PAINT, WM_SETCURSOR, WM_SYSKEYDOWN, WM_SYSKEYUP, WM_TIMER,
    WNDCLASSW, WS_EX_TOPMOST, WS_POPUP,
};

const WM_MOUSELEAVE: u32 = 0x02A3;
const COPIED_CLOSE_TIMER_ID: usize = 2;

use crate::capture::MonitorFrame;
use crate::win_util::{copy_bgra_to_clipboard, copy_text_to_clipboard, open_url, to_wide};
use crate::worker;

const OVERLAY_CLASS: &str = "ScreenToSearchRustOverlay";

const WM_APP_QR_READY: u32 = 0x8000 + 101;
const WM_APP_OCR_PARTIAL: u32 = 0x8000 + 102;
const WM_APP_OCR_FINAL: u32 = 0x8000 + 103;
const WM_APP_CROP_OCR: u32 = 0x8000 + 104;
const WM_APP_POINT_OCR: u32 = 0x8000 + 105;

pub const WM_APP_OVERLAY_CLOSED: u32 = 0x8000 + 30;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectionMode {
    Smart,
    Text,
    Rectangle,
    Lasso,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ButtonAction {
    ModeSmart,
    ModeText,
    Close,
    SearchText,
    Translate,
    CopyText,
    CopyImage,
    OpenQrLink,
    CopyQrContents,
}

#[derive(Debug, Clone)]
struct UiButton {
    rect: RectI,
    label: &'static str,
    action: ButtonAction,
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
    dpi: u32,
    settings: AppSettings,
    frame: Arc<RawBgraImage>,
    frame_dib: HBITMAP,
    shaded_dib: HBITMAP,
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
    mouse_tracking: bool,

    dragging: bool,
    start: Option<PointI>,
    drawing: Vec<PointI>,
    drag_word_start: Option<usize>,
    drag_group: Option<usize>,

    hover_word: Option<usize>,
    hover_char: Option<OcrTextPosition>,
    hover_line: Option<usize>,
    hover_qr: Option<usize>,
    hover_btn: Option<ButtonAction>,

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
    fn new(frame: MonitorFrame, settings: AppSettings, host_hwnd: HWND, cancel: Arc<AtomicBool>) -> Self {
        let dpi = frame.monitor.dpi_x.max(96);
        let w = frame.image.width as i32;
        let h = frame.image.height as i32;
        let (frame_dib, shaded_dib) = create_frame_dibs(&frame.image);
        let font_ui = create_font(scale_px(15, dpi), FW_SEMIBOLD.0 as i32);
        let font_small = create_font(scale_px(13, dpi), FW_NORMAL.0 as i32);

        let mut st = Self {
            hwnd: HWND::default(),
            host_hwnd,
            dpi,
            settings,
            frame: Arc::new(frame.image),
            frame_dib,
            shaded_dib,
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
            mouse_tracking: false,
            dragging: false,
            start: None,
            drawing: Vec::new(),
            drag_word_start: None,
            drag_group: None,
            hover_word: None,
            hover_char: None,
            hover_line: None,
            hover_qr: None,
            hover_btn: None,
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

    fn is_action_enabled(&self, action: ButtonAction) -> bool {
        match action {
            ButtonAction::SearchText | ButtonAction::Translate | ButtonAction::CopyText => self
                .selection
                .as_ref()
                .is_some_and(|sel| sel.text_ready && !sel.text.trim().is_empty()),
            ButtonAction::OpenQrLink => self
                .selection
                .as_ref()
                .is_some_and(|sel| get_web_link(&sel.text).is_some()),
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
        let gap = self.s(6);
        let bw = self.s(92);
        let bh = self.s(34);
        let status_w = if self.ocr_scanning { self.s(92) } else { 0 };
        let desired_w = pad * 2 + bw * 3 + gap * 2 + status_w;
        let tb_w = desired_w.min((self.width - margin * 2).max(self.s(200)));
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
        let x0 = loc.x + pad;
        self.toolbar_buttons = vec![
            UiButton { rect: RectI::new(x0, y, bw, bh), label: "Smart (A)", action: ButtonAction::ModeSmart },
            UiButton { rect: RectI::new(x0 + bw + gap, y, bw, bh), label: "Text (T)", action: ButtonAction::ModeText },
            UiButton { rect: RectI::new(x0 + (bw + gap) * 2, y, bw, bh), label: "Close", action: ButtonAction::Close },
        ];
    }

    fn layout_selection_panels(&mut self) {
        self.action_panel_rect = RectI::default();
        self.action_buttons.clear();
        self.qr_panel_rect = RectI::default();
        self.qr_buttons.clear();

        let Some(sel) = &self.selection else { return };
        let edge = self.s(10);
        let gap_y = self.s(12);
        let min_top = self.s(68);
        if let Some(qr) = &sel.qr_code {
            let pw = self.s(420).min((self.width - edge * 2).max(self.s(260)));
            let ph = self.s(104);
            let x = (sel.bounds.left() + (sel.bounds.width - pw) / 2).clamp(edge, (self.width - pw - edge).max(edge));
            let below = sel.bounds.bottom() + gap_y;
            let y = if below + ph <= self.height - edge {
                below
            } else {
                (sel.bounds.top() - ph - gap_y).max(min_top).min((self.height - ph - edge).max(edge))
            };
            self.qr_panel_rect = RectI::new(x, y, pw, ph);
            let mut bx = x + self.s(10);
            let by = y + ph - self.s(42);
            let bh = self.s(34);
            if get_web_link(&qr.text).is_some() {
                let open_w = self.s(120);
                self.qr_buttons.push(UiButton {
                    rect: RectI::new(bx, by, open_w, bh),
                    label: "Open link",
                    action: ButtonAction::OpenQrLink,
                });
                bx += open_w + self.s(8);
            }
            self.qr_buttons.push(UiButton {
                rect: RectI::new(bx, by, self.s(128), bh),
                label: "Copy contents",
                action: ButtonAction::CopyQrContents,
            });
        } else {
            let pad_x = self.s(8);
            let btn_gap = self.s(6);
            let bw = self.s(120);
            let bh = self.s(34);
            let desired_pw = pad_x * 2 + bw * 4 + btn_gap * 3;
            let pw = desired_pw.min((self.width - edge * 2).max(self.s(260)));
            let ph = self.s(48);
            let x = (sel.bounds.left() + (sel.bounds.width - pw) / 2).clamp(edge, (self.width - pw - edge).max(edge));
            let below = sel.bounds.bottom() + gap_y;
            let y = if below + ph <= self.height - edge {
                below
            } else {
                (sel.bounds.top() - ph - gap_y).max(min_top).min((self.height - ph - edge).max(edge))
            };
            self.action_panel_rect = RectI::new(x, y, pw, ph);
            let eff_bw = ((pw - pad_x * 2 - btn_gap * 3) / 4).max(self.s(56));
            let by = y + (ph - bh) / 2;
            self.action_buttons = vec![
                UiButton { rect: RectI::new(x + pad_x, by, eff_bw, bh), label: "Search text", action: ButtonAction::SearchText },
                UiButton { rect: RectI::new(x + pad_x + (eff_bw + btn_gap), by, eff_bw, bh), label: "Translate", action: ButtonAction::Translate },
                UiButton { rect: RectI::new(x + pad_x + (eff_bw + btn_gap) * 2, by, eff_bw, bh), label: "Copy text", action: ButtonAction::CopyText },
                UiButton { rect: RectI::new(x + pad_x + (eff_bw + btn_gap) * 3, by, eff_bw, bh), label: "Copy image", action: ButtonAction::CopyImage },
            ];
        }
    }

    fn hit_test_button(&self, pt: PointI) -> Option<ButtonAction> {
        for b in self.toolbar_buttons.iter().chain(&self.action_buttons).chain(&self.qr_buttons) {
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
        self.layout_toolbar();
        self.invalidate_all();
    }

    fn commit(&mut self, sel: SelectionState) {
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
        });
    }

    fn select_shape(&mut self, bounds: RectI, polygon: Option<Vec<PointI>>, auto_classify: bool) {
        if bounds.width < 8 || bounds.height < 8 {
            return;
        }
        let Ok(crop) = self.frame.crop(bounds, polygon.as_deref(), polygon.is_some()) else {
            return;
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
        });

        let version = self.selection_version;
        let hwnd_raw = self.hwnd.0 as isize;
        let cancel = self.cancel.clone();
        std::thread::spawn(move || {
            let opts = OcrOptions { max_side: 0, include_characters: false, ..Default::default() };
            let text = match worker::recognize_raw(&crop, opts, None, None, &cancel) {
                Ok(out) => out.document.text.trim().to_string(),
                Err(_) => String::new(),
            };
            if !cancel.load(Ordering::Relaxed) {
                let msg = Box::new(CropOcrMsg { version, text });
                unsafe {
                    let _ = PostMessageW(Some(HWND(hwnd_raw as *mut _)), WM_APP_CROP_OCR, WPARAM(0), LPARAM(Box::into_raw(msg) as isize));
                }
            }
        });
    }

    fn recognize_at_point(&self, pt: PointI) {
        let frame = RectI::new(0, 0, self.width, self.height);
        let area = RectI::new(pt.x - 120, pt.y - 55, 240, 110).intersect(frame);
        let Ok(crop) = self.frame.crop(area, None, false) else { return };
        let version = self.selection_version;
        let hwnd_raw = self.hwnd.0 as isize;
        let cancel = self.cancel.clone();
        std::thread::spawn(move || {
            let opts = OcrOptions { max_side: 0, include_characters: true, ..Default::default() };
            if let Ok(out) = worker::recognize_raw(&crop, opts, None, None, &cancel) {
                let msg = Box::new(PointOcrMsg { version, point: pt, area, doc: out.document });
                unsafe {
                    let _ = PostMessageW(Some(HWND(hwnd_raw as *mut _)), WM_APP_POINT_OCR, WPARAM(0), LPARAM(Box::into_raw(msg) as isize));
                }
            }
        });
    }

    fn execute_action(&mut self, action: ButtonAction) {
        match action {
            ButtonAction::ModeSmart => self.set_mode(SelectionMode::Smart),
            ButtonAction::ModeText => self.set_mode(SelectionMode::Text),
            ButtonAction::Close => self.close_all(),
            ButtonAction::SearchText => {
                if let Some(sel) = &self.selection {
                    if !sel.text.trim().is_empty() {
                        open_url(&search_url(&self.settings.search_engine, &sel.text));
                        self.close_all();
                    }
                }
            }
            ButtonAction::Translate => {
                if let Some(sel) = &self.selection {
                    if !sel.text.trim().is_empty() {
                        open_url(&translate_url(&self.settings.language, &sel.text));
                        self.close_all();
                    }
                }
            }
            ButtonAction::CopyText => {
                if let Some(sel) = &self.selection {
                    if sel.text_ready && !sel.text.trim().is_empty() && copy_text_to_clipboard(self.hwnd, sel.text.trim()).is_ok() {
                        self.trigger_copied_feedback(ButtonAction::CopyText);
                    }
                }
            }
            ButtonAction::CopyImage => {
                if let Some(sel) = &self.selection {
                    if let Ok(crop) = self.frame.crop(sel.bounds, sel.polygon.as_deref(), false) {
                        if copy_bgra_to_clipboard(self.hwnd, &crop).is_ok() {
                            self.trigger_copied_feedback(ButtonAction::CopyImage);
                        }
                    }
                }
            }
            ButtonAction::OpenQrLink => {
                if let Some(sel) = &self.selection {
                    if let Some(url) = get_web_link(&sel.text) {
                        open_url(&url);
                        self.close_all();
                    }
                }
            }
            ButtonAction::CopyQrContents => {
                if let Some(sel) = &self.selection {
                    if copy_text_to_clipboard(self.hwnd, &sel.text).is_ok() {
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

            // 1. Pre-shaded background (fast BitBlt)
            let old_src = SelectObject(src_dc, self.shaded_dib.into());
            let _ = BitBlt(mem_dc, 0, 0, clip.width, clip.height, Some(src_dc), clip.x, clip.y, SRCCOPY);

            // 2. Unshaded selection area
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

            // 3. Smart/Text word & character highlights
            if matches!(self.mode, SelectionMode::Smart | SelectionMode::Text) {
                let mut drag_range: Option<(usize, usize)> = None;
                let mut drag_char_range: Option<OcrTextRange> = None;
                let mut sel_words: Option<&HashSet<usize>> = None;

                if self.dragging {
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
                            let b = if self.mode == SelectionMode::Text {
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
                            };
                            if b.inflate(2, 2).intersects(clip) {
                                draw_focus_rect(mem_dc, b, ox, oy);
                            }
                        }
                    }
                }
            }

            // 4. Smart mode QR highlights (bright cutout + border)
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

            // 5. Active drag preview (rectangle or lasso)
            if self.dragging {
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

            // 6. Floating dark toolbar, action panel, and QR preview panel
            self.draw_panel_and_buttons(mem_dc, self.toolbar_rect, &self.toolbar_buttons, ox, oy, None, true);
            if !self.action_panel_rect.is_empty() {
                self.draw_panel_and_buttons(mem_dc, self.action_panel_rect, &self.action_buttons, ox, oy, None, false);
            }
            if !self.qr_panel_rect.is_empty() {
                let qr_text = self.selection.as_ref().and_then(|s| s.qr_code.as_ref()).map(|q| q.text.as_str());
                self.draw_panel_and_buttons(mem_dc, self.qr_panel_rect, &self.qr_buttons, ox, oy, qr_text, false);
            }

            // Blit completed backbuffer to screen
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
                    bottom: panel.top() + self.s(54) + oy,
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
                    (ButtonAction::ModeSmart, SelectionMode::Smart) | (ButtonAction::ModeText, SelectionMode::Text)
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
                    btn.label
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
                unsafe { let _ = ShowWindow(h, show_cmd); }
                let focus = unsafe {
                    let mut pt = POINT::default();
                    if GetCursorPos(&mut pt).is_ok() && ScreenToClient(h, &mut pt).as_bool() {
                        let p = PointI::new(pt.x, pt.y);
                        if RectI::new(0, 0, w, h_px).contains_pt(p.x, p.y) { Some(p) } else { None }
                    } else {
                        None
                    }
                };
                // Zero-copy Arc clone for QR scanning on each monitor.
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

    // Strict cursor-monitor-first OCR queue: frames are sorted with the cursor monitor at index 0,
    // so running them in order on one coordinator thread guarantees secondary monitors never race
    // ahead of the user's active screen on the worker mutex.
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
        // Acquire foreground activation reliably even when triggered from a background
        // hold shortcut so the Taskbar yields to the fullscreen overlay and shell popups
        // (such as the Start Menu) dismiss instead of staying above it.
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
            let mut ps = PAINTSTRUCT::default();
            let hdc = unsafe { BeginPaint(hwnd, &mut ps) };
            st.paint(hdc, ps.rcPaint);
            unsafe { let _ = EndPaint(hwnd, &ps); }
            LRESULT(0)
        }
        WM_SETCURSOR => {
            let is_hand = st.hover_btn.is_some()
                || st.hover_qr.is_some()
                || st.hover_word.is_some()
                || st.hover_line.is_some();
            let id = if is_hand { IDC_HAND } else { IDC_CROSS };
            unsafe {
                if let Ok(c) = LoadCursorW(None, id) {
                    let _: HCURSOR = SetCursor(Some(c));
                }
            }
            LRESULT(1)
        }
        WM_LBUTTONDOWN => {
            let pt = lparam_point(lparam);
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
            if !st.dragging {
                let btn = st.hit_test_button(pt);
                if btn != st.hover_btn {
                    st.hover_btn = btn;
                    st.invalidate_rect(st.toolbar_rect);
                    st.invalidate_rect(st.action_panel_rect);
                    st.invalidate_rect(st.qr_panel_rect);
                }
                let qr = if btn.is_none() { st.find_qr_at(pt) } else { None };
                let text_mode = btn.is_none() && qr.is_none() && matches!(st.mode, SelectionMode::Smart | SelectionMode::Text);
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
                return LRESULT(0);
            }
            let clamped = st.clamp(pt);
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
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            if !st.dragging {
                return LRESULT(0);
            }
            unsafe { let _ = ReleaseCapture(); }
            st.dragging = false;
            let end = st.clamp(lparam_point(lparam));
            if let Some(start) = st.start {
                if is_tap(start, end) {
                    if let Some(qi) = st.find_qr_at(start) {
                        st.select_qr(qi);
                    } else if matches!(st.mode, SelectionMode::Smart | SelectionMode::Text) && st.drag_group.is_some() {
                        st.select_at_point(st.drag_group.unwrap(), st.drag_word_start, start);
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
                    } else {
                        let bounds = rect_between(start, end, st.width, st.height);
                        let words = words_inside(&st.hits, bounds);
                        if !words.is_empty() {
                            st.select_spatial_words(bounds, &words);
                        } else if st.mode == SelectionMode::Smart {
                            st.select_shape(bounds, None, true);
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
                    } else {
                        st.recognize_at_point(end);
                    }
                } else if st.mode == SelectionMode::Rectangle {
                    st.select_shape(rect_between(start, end, st.width, st.height), None, false);
                } else if st.mode == SelectionMode::Lasso {
                    st.drawing.push(end);
                    let poly = st.drawing.clone();
                    let bounds = lasso_bounds(&poly, st.width, st.height);
                    st.select_shape(bounds, Some(poly), false);
                }
            }
            st.start = None;
            st.drawing.clear();
            st.drag_word_start = None;
            st.drag_group = None;
            st.invalidate_all();
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            st.mouse_tracking = false;
            st.hover_word = None;
            st.hover_line = None;
            st.hover_char = None;
            st.hover_qr = None;
            st.hover_btn = None;
            st.invalidate_all();
            LRESULT(0)
        }
        WM_TIMER => {
            if wparam.0 == COPIED_CLOSE_TIMER_ID {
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
                    // Ctrl+C: copy QR contents, selected text, or cropped image.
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
                0x5A if ctrl => st.undo(), // Ctrl+Z
                0x2E | 0x08 => st.clear_selection(), // Delete / Backspace
                0x41 => st.set_mode(SelectionMode::Smart), // A
                0x54 => st.set_mode(SelectionMode::Text), // T
                0x52 => st.set_mode(SelectionMode::Rectangle), // R
                0x4C => st.set_mode(SelectionMode::Lasso), // L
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
                    if sel.auto_classify && !sel.text.is_empty() {
                        sel.mode = SelectionMode::Text;
                    }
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
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                drop(Box::from_raw(ptr));
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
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
#[path = "../../../../tools/native_demo.rs"]
mod native_demo;
