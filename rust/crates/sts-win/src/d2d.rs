use sts_core::models::{PointI, RawBgraImage, RectI};
use windows::core::{Interface, PCWSTR};
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_IGNORE, D2D1_COLOR_F, D2D1_FIGURE_BEGIN_FILLED, D2D1_FIGURE_BEGIN_HOLLOW,
    D2D1_FIGURE_END_CLOSED, D2D1_FIGURE_END_OPEN, D2D1_PIXEL_FORMAT, D2D_RECT_F, D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Bitmap, ID2D1Factory, ID2D1Geometry, ID2D1HwndRenderTarget,
    ID2D1Layer, ID2D1PathGeometry, ID2D1SolidColorBrush, D2D1_ANTIALIAS_MODE_ALIASED,
    D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR,
    D2D1_BITMAP_PROPERTIES, D2D1_ELLIPSE, D2D1_FACTORY_TYPE_SINGLE_THREADED,
    D2D1_HWND_RENDER_TARGET_PROPERTIES, D2D1_LAYER_PARAMETERS, D2D1_PRESENT_OPTIONS_IMMEDIATELY,
    D2D1_QUADRATIC_BEZIER_SEGMENT, D2D1_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_TYPE_DEFAULT,
    D2D1_ROUNDED_RECT, D2D1_STROKE_STYLE_PROPERTIES, D2D1_CAP_STYLE_ROUND, D2D1_LINE_JOIN_ROUND,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat, DWRITE_FACTORY_TYPE_SHARED,
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_NORMAL,
    DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_PARAGRAPH_ALIGNMENT_NEAR, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING,
    DWRITE_WORD_WRAPPING_NO_WRAP, DWRITE_WORD_WRAPPING_WRAP,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows_numerics::{Matrix3x2, Vector2};

use crate::win_util::to_wide;

#[inline]
pub const fn rgba(r: u8, g: u8, b: u8, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: r as f32 / 255.0,
        g: g as f32 / 255.0,
        b: b as f32 / 255.0,
        a,
    }
}

#[inline]
pub fn rect_f(r: RectI) -> D2D_RECT_F {
    D2D_RECT_F {
        left: r.left() as f32,
        top: r.top() as f32,
        right: r.right() as f32,
        bottom: r.bottom() as f32,
    }
}

#[inline]
fn pt_f(x: f32, y: f32) -> Vector2 {
    Vector2 { X: x, Y: y }
}

pub struct D2dOverlayRenderer {
    factory: ID2D1Factory,
    _dwrite: IDWriteFactory,
    rt: ID2D1HwndRenderTarget,
    frame_bmp: ID2D1Bitmap,
    brush: ID2D1SolidColorBrush,
    layer: ID2D1Layer,
    round_stroke: windows::Win32::Graphics::Direct2D::ID2D1StrokeStyle,
    fmt_ui: IDWriteTextFormat,
    fmt_small: IDWriteTextFormat,
    fmt_badge: IDWriteTextFormat,
    fmt_wrap: IDWriteTextFormat,
    width: u32,
    height: u32,
}

impl D2dOverlayRenderer {
    pub fn new(hwnd: HWND, frame: &RawBgraImage, dpi: u32) -> Result<Self, String> {
        unsafe {
            let factory: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)
                .map_err(|e| format!("D2D1CreateFactory: {e}"))?;
            let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)
                .map_err(|e| format!("DWriteCreateFactory: {e}"))?;

            let rt_props = D2D1_RENDER_TARGET_PROPERTIES {
                r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_IGNORE,
                },
                // Keep 96 DPI so Direct2D coordinates map 1:1 with physical pixels.
                dpiX: 96.0,
                dpiY: 96.0,
                ..Default::default()
            };
            let hwnd_props = D2D1_HWND_RENDER_TARGET_PROPERTIES {
                hwnd,
                pixelSize: D2D_SIZE_U {
                    width: frame.width.max(1),
                    height: frame.height.max(1),
                },
                presentOptions: D2D1_PRESENT_OPTIONS_IMMEDIATELY,
            };
            let rt = factory
                .CreateHwndRenderTarget(&rt_props, &hwnd_props)
                .map_err(|e| format!("CreateHwndRenderTarget: {e}"))?;

            let bmp_props = D2D1_BITMAP_PROPERTIES {
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_IGNORE,
                },
                dpiX: 96.0,
                dpiY: 96.0,
            };
            let frame_bmp = rt
                .CreateBitmap(
                    D2D_SIZE_U {
                        width: frame.width,
                        height: frame.height,
                    },
                    Some(frame.data.as_ptr() as *const _),
                    frame.stride as u32,
                    &bmp_props,
                )
                .map_err(|e| format!("CreateBitmap: {e}"))?;

            let brush = rt
                .CreateSolidColorBrush(&rgba(255, 255, 255, 1.0), None)
                .map_err(|e| format!("CreateSolidColorBrush: {e}"))?;
            let layer = rt
                .CreateLayer(None)
                .map_err(|e| format!("CreateLayer: {e}"))?;

            let stroke_props = D2D1_STROKE_STYLE_PROPERTIES {
                startCap: D2D1_CAP_STYLE_ROUND,
                endCap: D2D1_CAP_STYLE_ROUND,
                lineJoin: D2D1_LINE_JOIN_ROUND,
                ..Default::default()
            };
            let round_stroke = factory
                .CreateStrokeStyle(&stroke_props, None)
                .map_err(|e| format!("CreateStrokeStyle: {e}"))?;

            let scale = (dpi.max(96) as f32) / 96.0;
            let fmt_ui = make_text_format(
                &dwrite,
                "Segoe UI",
                13.5 * scale,
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                DWRITE_TEXT_ALIGNMENT_CENTER,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                DWRITE_WORD_WRAPPING_NO_WRAP,
            )?;
            let fmt_small = make_text_format(
                &dwrite,
                "Segoe UI",
                12.0 * scale,
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_TEXT_ALIGNMENT_CENTER,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                DWRITE_WORD_WRAPPING_NO_WRAP,
            )?;
            let fmt_badge = make_text_format(
                &dwrite,
                "Segoe UI",
                11.0 * scale,
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                DWRITE_WORD_WRAPPING_NO_WRAP,
            )?;
            let fmt_wrap = make_text_format(
                &dwrite,
                "Segoe UI",
                12.5 * scale,
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
                DWRITE_WORD_WRAPPING_WRAP,
            )?;

            Ok(Self {
                factory,
                _dwrite: dwrite,
                rt,
                frame_bmp,
                brush,
                layer,
                round_stroke,
                fmt_ui,
                fmt_small,
                fmt_badge,
                fmt_wrap,
                width: frame.width,
                height: frame.height,
            })
        }
    }

    pub fn begin(&self) {
        unsafe {
            self.rt.BeginDraw();
            self.rt.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
        }
    }

    pub fn end(&self) -> Result<(), windows::core::Error> {
        unsafe { self.rt.EndDraw(None, None) }
    }

    pub fn draw_frame_with_scrim(&self, scrim_alpha: f32) {
        let full = D2D_RECT_F {
            left: 0.0,
            top: 0.0,
            right: self.width as f32,
            bottom: self.height as f32,
        };
        unsafe {
            self.rt.DrawBitmap(
                &self.frame_bmp,
                Some(&full),
                1.0,
                D2D1_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR,
                Some(&full),
            );
            if scrim_alpha > 0.001 {
                self.brush.SetColor(&rgba(8, 12, 22, scrim_alpha));
                self.rt.FillRectangle(&full, &self.brush);
            }
        }
    }

    pub fn draw_unshaded_rect(&self, bounds: RectI) {
        if bounds.is_empty() {
            return;
        }
        let r = rect_f(bounds);
        unsafe {
            self.rt.DrawBitmap(
                &self.frame_bmp,
                Some(&r),
                1.0,
                D2D1_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR,
                Some(&r),
            );
        }
    }

    pub fn draw_unshaded_polygon(&self, bounds: RectI, poly: &[PointI]) {
        if bounds.is_empty() || poly.len() < 3 {
            return;
        }
        let Ok(geo) = self.build_smooth_path(poly, true) else {
            self.draw_unshaded_rect(bounds);
            return;
        };
        let r = rect_f(bounds);
        let mask: ID2D1Geometry = geo.cast().unwrap();
        let params = D2D1_LAYER_PARAMETERS {
            contentBounds: r,
            geometricMask: std::mem::ManuallyDrop::new(Some(mask)),
            maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
            maskTransform: Matrix3x2::identity(),
            opacity: 1.0,
            opacityBrush: std::mem::ManuallyDrop::new(None),
            layerOptions: Default::default(),
        };
        unsafe {
            self.rt.PushLayer(&params, &self.layer);
            self.rt.DrawBitmap(
                &self.frame_bmp,
                Some(&r),
                1.0,
                D2D1_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR,
                Some(&r),
            );
            self.rt.PopLayer();
            let mut p = params;
            std::mem::ManuallyDrop::drop(&mut p.geometricMask);
            std::mem::ManuallyDrop::drop(&mut p.opacityBrush);
        }
    }

    /// Draws an anti-aliased Bezier stroke with soft blue outer glow and crisp white inner ink.
    pub fn draw_smooth_lasso(&self, pts: &[PointI], closed: bool) {
        if pts.len() < 2 {
            return;
        }
        let Ok(geo) = self.build_smooth_path(pts, closed) else {
            return;
        };
        unsafe {
            self.brush.SetColor(&rgba(76, 152, 255, 0.42));
            self.rt.DrawGeometry(&geo, &self.brush, 7.5, Some(&self.round_stroke));
            self.brush.SetColor(&rgba(120, 192, 255, 0.85));
            self.rt.DrawGeometry(&geo, &self.brush, 3.5, Some(&self.round_stroke));
            self.brush.SetColor(&rgba(255, 255, 255, 0.98));
            self.rt.DrawGeometry(&geo, &self.brush, 1.8, Some(&self.round_stroke));
        }
    }

    pub fn draw_selection_rect(&self, bounds: RectI, show_handles: bool, dpi: u32) {
        if bounds.is_empty() {
            return;
        }
        let r = rect_f(bounds);
        let rad = 3.0;
        let rr = D2D1_ROUNDED_RECT { rect: r, radiusX: rad, radiusY: rad };
        unsafe {
            self.brush.SetColor(&rgba(66, 138, 255, 0.45));
            self.rt.DrawRoundedRectangle(&rr, &self.brush, 5.5, Some(&self.round_stroke));
            self.brush.SetColor(&rgba(255, 255, 255, 0.96));
            self.rt.DrawRoundedRectangle(&rr, &self.brush, 1.75, Some(&self.round_stroke));

            if show_handles {
                let hr = (5.0 * (dpi.max(96) as f32 / 96.0)).max(4.5);
                let mx = (r.left + r.right) * 0.5;
                let my = (r.top + r.bottom) * 0.5;
                let handles = [
                    pt_f(r.left, r.top),
                    pt_f(mx, r.top),
                    pt_f(r.right, r.top),
                    pt_f(r.right, my),
                    pt_f(r.right, r.bottom),
                    pt_f(mx, r.bottom),
                    pt_f(r.left, r.bottom),
                    pt_f(r.left, my),
                ];
                for pt in handles {
                    let e = D2D1_ELLIPSE {
                        point: pt,
                        radiusX: hr,
                        radiusY: hr,
                    };
                    self.brush.SetColor(&rgba(255, 255, 255, 0.98));
                    self.rt.FillEllipse(&e, &self.brush);
                    self.brush.SetColor(&rgba(52, 118, 232, 0.95));
                    self.rt.DrawEllipse(&e, &self.brush, 2.0, None);
                }
            }
        }
    }

    /// Live Text-style soft translucent rounded pill highlight for selected words/characters.
    pub fn draw_text_pill(&self, bounds: RectI) {
        if bounds.is_empty() {
            return;
        }
        let r = D2D_RECT_F {
            left: bounds.left() as f32 - 2.0,
            top: bounds.top() as f32 - 1.5,
            right: bounds.right() as f32 + 2.0,
            bottom: bounds.bottom() as f32 + 1.5,
        };
        let rr = D2D1_ROUNDED_RECT { rect: r, radiusX: 4.0, radiusY: 4.0 };
        unsafe {
            self.brush.SetColor(&rgba(86, 158, 255, 0.30));
            self.rt.FillRoundedRectangle(&rr, &self.brush);
            self.brush.SetColor(&rgba(148, 204, 255, 0.92));
            self.rt.DrawRoundedRectangle(&rr, &self.brush, 1.5, None);
        }
    }

    pub fn draw_hover_pill(&self, bounds: RectI) {
        if bounds.is_empty() {
            return;
        }
        let r = D2D_RECT_F {
            left: bounds.left() as f32 - 2.0,
            top: bounds.top() as f32 - 1.5,
            right: bounds.right() as f32 + 2.0,
            bottom: bounds.bottom() as f32 + 1.5,
        };
        let rr = D2D1_ROUNDED_RECT { rect: r, radiusX: 4.0, radiusY: 4.0 };
        unsafe {
            self.brush.SetColor(&rgba(255, 255, 255, 0.14));
            self.rt.FillRoundedRectangle(&rr, &self.brush);
            self.brush.SetColor(&rgba(255, 255, 255, 0.85));
            self.rt.DrawRoundedRectangle(&rr, &self.brush, 1.25, None);
        }
    }

    pub fn draw_barcode_highlight(&self, bounds: RectI, active: bool, tag: &str, dpi: u32) {
        if bounds.is_empty() {
            return;
        }
        self.draw_unshaded_rect(bounds);
        let r = rect_f(bounds);
        let rr = D2D1_ROUNDED_RECT { rect: r, radiusX: 6.0, radiusY: 6.0 };
        unsafe {
            self.brush.SetColor(&if active {
                rgba(104, 224, 255, 0.50)
            } else {
                rgba(56, 175, 240, 0.35)
            });
            self.rt.DrawRoundedRectangle(&rr, &self.brush, 6.0, Some(&self.round_stroke));
            self.brush.SetColor(&if active {
                rgba(255, 255, 255, 0.98)
            } else {
                rgba(108, 222, 255, 0.96)
            });
            self.rt.DrawRoundedRectangle(&rr, &self.brush, 2.0, Some(&self.round_stroke));

            // Small corner format badge
            let scale = dpi.max(96) as f32 / 96.0;
            let bh = 20.0 * scale;
            let bw = ((tag.chars().count() as f32 * 6.8 + 14.0) * scale).max(48.0 * scale);
            let bx = r.left;
            let by = (r.top - bh - 4.0 * scale).max(4.0);
            let br = D2D_RECT_F { left: bx, top: by, right: bx + bw, bottom: by + bh };
            let brr = D2D1_ROUNDED_RECT { rect: br, radiusX: 5.0 * scale, radiusY: 5.0 * scale };
            self.brush.SetColor(&rgba(16, 23, 36, 0.90));
            self.rt.FillRoundedRectangle(&brr, &self.brush);
            self.brush.SetColor(&rgba(108, 222, 255, 0.75));
            self.rt.DrawRoundedRectangle(&brr, &self.brush, 1.0, None);
            let text_r = D2D_RECT_F {
                left: br.left + 6.0 * scale,
                top: br.top,
                right: br.right - 4.0 * scale,
                bottom: br.bottom,
            };
            self.brush.SetColor(&rgba(232, 246, 255, 1.0));
            self.draw_text(tag, text_r, &self.fmt_badge);
        }
    }

    /// Translucent glass panel with subtle drop shadow and crisp inner highlight border.
    pub fn draw_glass_panel(&self, panel: RectI, radius: f32) {
        if panel.is_empty() {
            return;
        }
        let r = rect_f(panel);
        unsafe {
            // Soft outer shadow
            let shadow = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: r.left - 2.0,
                    top: r.top + 3.0,
                    right: r.right + 2.0,
                    bottom: r.bottom + 5.0,
                },
                radiusX: radius + 2.0,
                radiusY: radius + 2.0,
            };
            self.brush.SetColor(&rgba(0, 0, 0, 0.38));
            self.rt.FillRoundedRectangle(&shadow, &self.brush);

            let rr = D2D1_ROUNDED_RECT { rect: r, radiusX: radius, radiusY: radius };
            self.brush.SetColor(&rgba(20, 26, 39, 0.90));
            self.rt.FillRoundedRectangle(&rr, &self.brush);
            self.brush.SetColor(&rgba(255, 255, 255, 0.14));
            self.rt.DrawRoundedRectangle(&rr, &self.brush, 1.0, None);
        }
    }

    pub fn draw_button(
        &self,
        rect: RectI,
        label: &str,
        radius: f32,
        fill: D2D1_COLOR_F,
        border: D2D1_COLOR_F,
        text_color: D2D1_COLOR_F,
        swatch_rgb: Option<(u8, u8, u8)>,
        dpi: u32,
    ) {
        let r = rect_f(rect);
        let rr = D2D1_ROUNDED_RECT { rect: r, radiusX: radius, radiusY: radius };
        unsafe {
            self.brush.SetColor(&fill);
            self.rt.FillRoundedRectangle(&rr, &self.brush);
            self.brush.SetColor(&border);
            self.rt.DrawRoundedRectangle(&rr, &self.brush, 1.0, None);

            let mut text_rect = r;
            if let Some((sr, sg, sb)) = swatch_rgb {
                let scale = dpi.max(96) as f32 / 96.0;
                let sw_r = 6.0 * scale;
                let cx = r.left + 12.0 * scale;
                let cy = (r.top + r.bottom) * 0.5;
                let ell = D2D1_ELLIPSE {
                    point: pt_f(cx, cy),
                    radiusX: sw_r,
                    radiusY: sw_r,
                };
                self.brush.SetColor(&rgba(sr, sg, sb, 1.0));
                self.rt.FillEllipse(&ell, &self.brush);
                self.brush.SetColor(&rgba(255, 255, 255, 0.75));
                self.rt.DrawEllipse(&ell, &self.brush, 1.2, None);
                text_rect.left += 16.0 * scale;
            }
            self.brush.SetColor(&text_color);
            self.draw_text(label, text_rect, &self.fmt_ui);
        }
    }

    pub fn draw_small_text_centered(&self, text: &str, rect: RectI, color: D2D1_COLOR_F) {
        unsafe {
            self.brush.SetColor(&color);
            self.draw_text(text, rect_f(rect), &self.fmt_small);
        }
    }

    pub fn draw_code_preview_box(&self, panel: RectI, badge: &str, preview: &str, dpi: u32) {
        let scale = dpi.max(96) as f32 / 96.0;
        let pad = 10.0 * scale;
        let header_h = 20.0 * scale;
        let header_r = D2D_RECT_F {
            left: panel.left() as f32 + pad,
            top: panel.top() as f32 + 7.0 * scale,
            right: panel.right() as f32 - pad,
            bottom: panel.top() as f32 + 7.0 * scale + header_h,
        };
        let box_r = D2D_RECT_F {
            left: panel.left() as f32 + pad,
            top: header_r.bottom + 4.0 * scale,
            right: panel.right() as f32 - pad,
            bottom: header_r.bottom + 46.0 * scale,
        };
        let box_rr = D2D1_ROUNDED_RECT {
            rect: box_r,
            radiusX: 6.0 * scale,
            radiusY: 6.0 * scale,
        };
        unsafe {
            self.brush.SetColor(&rgba(130, 212, 255, 0.95));
            self.draw_text(badge, header_r, &self.fmt_badge);

            self.brush.SetColor(&rgba(12, 16, 26, 0.88));
            self.rt.FillRoundedRectangle(&box_rr, &self.brush);
            self.brush.SetColor(&rgba(255, 255, 255, 0.08));
            self.rt.DrawRoundedRectangle(&box_rr, &self.brush, 1.0, None);

            let text_r = D2D_RECT_F {
                left: box_r.left + 8.0 * scale,
                top: box_r.top + 5.0 * scale,
                right: box_r.right - 8.0 * scale,
                bottom: box_r.bottom - 4.0 * scale,
            };
            self.brush.SetColor(&rgba(235, 241, 250, 0.96));
            self.draw_text(preview, text_r, &self.fmt_wrap);
        }
    }

    /// Draws an 11x11 pixel-accurate magnifying loupe floating near `cursor`.
    pub fn draw_loupe(
        &self,
        frame: &RawBgraImage,
        cursor: PointI,
        canvas_w: i32,
        canvas_h: i32,
        dpi: u32,
        show_color_readout: bool,
    ) {
        let scale = dpi.max(96) as f32 / 96.0;
        const GRID: i32 = 11; // 11x11 pixels centered on cursor
        const HALF: i32 = GRID / 2;
        let cell = (11.0 * scale).round().max(9.0);
        let grid_px = cell * GRID as f32;
        let footer_h = if show_color_readout { 44.0 * scale } else { 24.0 * scale };
        let pad = 6.0 * scale;
        let box_w = grid_px + pad * 2.0;
        let box_h = grid_px + pad * 2.0 + footer_h;

        let offset = 22.0 * scale;
        let mut lx = cursor.x as f32 + offset;
        let mut ly = cursor.y as f32 + offset;
        if lx + box_w + 8.0 > canvas_w as f32 {
            lx = (cursor.x as f32 - offset - box_w).max(8.0);
        }
        if ly + box_h + 8.0 > canvas_h as f32 {
            ly = (cursor.y as f32 - offset - box_h).max(8.0);
        }

        let panel_rect = RectI::new(lx as i32, ly as i32, box_w as i32, box_h as i32);
        self.draw_glass_panel(panel_rect, 10.0 * scale);

        let gx = lx + pad;
        let gy = ly + pad;

        unsafe {
            self.rt.SetAntialiasMode(D2D1_ANTIALIAS_MODE_ALIASED);
            for dy in -HALF..=HALF {
                for dx in -HALF..=HALF {
                    let sx = cursor.x + dx;
                    let sy = cursor.y + dy;
                    let (r, g, b) = frame.pixel_rgb(sx, sy).unwrap_or((16, 20, 28));
                    let pr = D2D_RECT_F {
                        left: gx + (dx + HALF) as f32 * cell,
                        top: gy + (dy + HALF) as f32 * cell,
                        right: gx + (dx + HALF + 1) as f32 * cell,
                        bottom: gy + (dy + HALF + 1) as f32 * cell,
                    };
                    self.brush.SetColor(&rgba(r, g, b, 1.0));
                    self.rt.FillRectangle(&pr, &self.brush);
                }
            }

            // Subtle pixel grid lines
            self.brush.SetColor(&rgba(255, 255, 255, 0.14));
            for i in 0..=GRID {
                let f = i as f32 * cell;
                self.rt.DrawLine(pt_f(gx + f, gy), pt_f(gx + f, gy + grid_px), &self.brush, 1.0, None);
                self.rt.DrawLine(pt_f(gx, gy + f), pt_f(gx + grid_px, gy + f), &self.brush, 1.0, None);
            }

            // Center pixel reticle
            let cx0 = gx + HALF as f32 * cell;
            let cy0 = gy + HALF as f32 * cell;
            let center_r = D2D_RECT_F {
                left: cx0,
                top: cy0,
                right: cx0 + cell,
                bottom: cy0 + cell,
            };
            self.brush.SetColor(&rgba(0, 0, 0, 0.85));
            self.rt.DrawRectangle(&center_r, &self.brush, 3.0, None);
            self.brush.SetColor(&rgba(255, 255, 255, 0.98));
            self.rt.DrawRectangle(&center_r, &self.brush, 1.5, None);
            self.rt.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);

            let (r, g, b) = frame.pixel_rgb(cursor.x, cursor.y).unwrap_or((0, 0, 0));
            if show_color_readout {
                let sw_s = 22.0 * scale;
                let sw_r = D2D_RECT_F {
                    left: gx + 2.0 * scale,
                    top: gy + grid_px + 10.0 * scale,
                    right: gx + 2.0 * scale + sw_s,
                    bottom: gy + grid_px + 10.0 * scale + sw_s,
                };
                let sw_rr = D2D1_ROUNDED_RECT { rect: sw_r, radiusX: 5.0 * scale, radiusY: 5.0 * scale };
                self.brush.SetColor(&rgba(r, g, b, 1.0));
                self.rt.FillRoundedRectangle(&sw_rr, &self.brush);
                self.brush.SetColor(&rgba(255, 255, 255, 0.7));
                self.rt.DrawRoundedRectangle(&sw_rr, &self.brush, 1.0, None);

                let hex = format!("#{r:02X}{g:02X}{b:02X}");
                let rgb_str = format!("rgb({r}, {g}, {b})");
                let hex_r = D2D_RECT_F {
                    left: sw_r.right + 8.0 * scale,
                    top: gy + grid_px + 6.0 * scale,
                    right: gx + grid_px,
                    bottom: gy + grid_px + 24.0 * scale,
                };
                let rgb_r = D2D_RECT_F {
                    left: sw_r.right + 8.0 * scale,
                    top: gy + grid_px + 22.0 * scale,
                    right: gx + grid_px,
                    bottom: gy + grid_px + 40.0 * scale,
                };
                self.brush.SetColor(&rgba(244, 248, 255, 1.0));
                self.draw_text(&hex, hex_r, &self.fmt_badge);
                self.brush.SetColor(&rgba(165, 182, 206, 0.95));
                self.draw_text(&rgb_str, rgb_r, &self.fmt_badge);
            } else {
                let coord = format!("{}, {}  #{r:02X}{g:02X}{b:02X}", cursor.x, cursor.y);
                let cr = D2D_RECT_F {
                    left: gx,
                    top: gy + grid_px + 4.0 * scale,
                    right: gx + grid_px,
                    bottom: gy + grid_px + footer_h,
                };
                self.brush.SetColor(&rgba(205, 218, 236, 0.95));
                self.draw_text(&coord, cr, &self.fmt_small);
            }
        }
    }

    fn draw_text(&self, text: &str, rect: D2D_RECT_F, fmt: &IDWriteTextFormat) {
        let wide = to_wide(text);
        let len = wide.len().saturating_sub(1);
        if len == 0 {
            return;
        }
        unsafe {
            self.rt.DrawText(
                &wide[..len],
                fmt,
                &rect,
                &self.brush,
                Default::default(),
                Default::default(),
            );
        }
    }

    fn build_smooth_path(&self, pts: &[PointI], closed: bool) -> Result<ID2D1PathGeometry, String> {
        unsafe {
            let geo = self
                .factory
                .CreatePathGeometry()
                .map_err(|e| format!("CreatePathGeometry: {e}"))?;
            let sink = geo.Open().map_err(|e| format!("Open sink: {e}"))?;
            let begin = if closed {
                D2D1_FIGURE_BEGIN_FILLED
            } else {
                D2D1_FIGURE_BEGIN_HOLLOW
            };
            let first = pt_f(pts[0].x as f32, pts[0].y as f32);
            sink.BeginFigure(first, begin);
            if pts.len() == 2 {
                sink.AddLine(pt_f(pts[1].x as f32, pts[1].y as f32));
            } else {
                // Smooth quadratic midpoint Bezier spline for organic ink curves
                for i in 1..pts.len() - 1 {
                    let cur = pt_f(pts[i].x as f32, pts[i].y as f32);
                    let nxt = pt_f(pts[i + 1].x as f32, pts[i + 1].y as f32);
                    let mid = pt_f((cur.X + nxt.X) * 0.5, (cur.Y + nxt.Y) * 0.5);
                    sink.AddQuadraticBezier(&D2D1_QUADRATIC_BEZIER_SEGMENT {
                        point1: cur,
                        point2: mid,
                    });
                }
                let last = pts[pts.len() - 1];
                sink.AddLine(pt_f(last.x as f32, last.y as f32));
            }
            sink.EndFigure(if closed {
                D2D1_FIGURE_END_CLOSED
            } else {
                D2D1_FIGURE_END_OPEN
            });
            sink.Close().map_err(|e| format!("Close sink: {e}"))?;
            Ok(geo)
        }
    }
}

fn make_text_format(
    dwrite: &IDWriteFactory,
    family: &str,
    size: f32,
    weight: windows::Win32::Graphics::DirectWrite::DWRITE_FONT_WEIGHT,
    align: windows::Win32::Graphics::DirectWrite::DWRITE_TEXT_ALIGNMENT,
    valign: windows::Win32::Graphics::DirectWrite::DWRITE_PARAGRAPH_ALIGNMENT,
    wrap: windows::Win32::Graphics::DirectWrite::DWRITE_WORD_WRAPPING,
) -> Result<IDWriteTextFormat, String> {
    let fam_w = to_wide(family);
    let loc_w = to_wide("en-US");
    unsafe {
        let fmt = dwrite
            .CreateTextFormat(
                PCWSTR(fam_w.as_ptr()),
                None,
                weight,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                size,
                PCWSTR(loc_w.as_ptr()),
            )
            .map_err(|e| format!("CreateTextFormat: {e}"))?;
        let _ = fmt.SetTextAlignment(align);
        let _ = fmt.SetParagraphAlignment(valign);
        let _ = fmt.SetWordWrapping(wrap);
        Ok(fmt)
    }
}
