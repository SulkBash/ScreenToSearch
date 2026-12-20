use super::*;
use crate::capture::MonitorInfo;
use std::path::{Path, PathBuf};
use sts_core::ocr::OcrEngine;
use windows::Win32::Graphics::Gdi::GdiFlush;

fn center(rect: RectI) -> PointI {
    PointI::new(rect.x + rect.width / 2, rect.y + rect.height / 2)
}

fn point_array(point: PointI) -> [i32; 2] {
    [point.x, point.y]
}

fn targets(dir: &Path, scene: &str, points: [PointI; 3]) {
    let data = serde_json::to_string(&points.map(point_array)).unwrap();
    std::fs::write(dir.join(format!("{scene}-targets.json")), data).unwrap();
}

fn state(dir: &Path, scene: &str) -> SurfaceState {
    let image =
        RawBgraImage::from_encoded(&std::fs::read(dir.join(format!("{scene}.png"))).unwrap())
            .unwrap();
    assert_eq!((image.width, image.height), (1920, 1080));
    offscreen_surface(image)
}

fn offscreen_surface(image: RawBgraImage) -> SurfaceState {
    let bounds = RectI::new(0, 0, image.width as i32, image.height as i32);
    let frame = MonitorFrame {
        monitor: MonitorInfo {
            device_name: String::from("Offscreen capture"),
            bounds,
            is_primary: true,
            dpi_x: 192,
            dpi_y: 192,
            rotation_degrees: 0,
            hdr_enabled: false,
            sdr_white_scale: 1.0,
        },
        image,
        capture_ms: 0.0,
    };
    // An invalid, non-null HWND avoids broadcasting invalidations. Cancel the
    // asynchronous shape OCR worker; the harness recognizes the crop directly.
    let mut surface = SurfaceState::new(
        frame,
        AppSettings::default(),
        HWND(1 as *mut _),
        Arc::new(AtomicBool::new(true)),
    );
    surface.hwnd = HWND(1 as *mut _);
    surface.ocr_scanning = false;
    surface.layout_toolbar();
    surface
}

fn render_rgba(surface: &SurfaceState) -> Vec<u8> {
    let w = surface.width;
    let h = surface.height;
    let info = BITMAPINFO {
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
    let mut rgba = unsafe {
        let screen = GetDC(None);
        let dc = CreateCompatibleDC(Some(screen));
        let mut bits = ptr::null_mut();
        let bitmap =
            CreateDIBSection(Some(screen), &info, DIB_RGB_COLORS, &mut bits, None, 0).unwrap();
        let previous = SelectObject(dc, bitmap.into());
        surface.paint(
            dc,
            RECT {
                left: 0,
                top: 0,
                right: w,
                bottom: h,
            },
        );
        let _ = GdiFlush();
        let pixels = std::slice::from_raw_parts(bits.cast::<u8>(), (w * h * 4) as usize).to_vec();
        SelectObject(dc, previous);
        let _ = DeleteObject(bitmap.into());
        let _ = DeleteDC(dc);
        ReleaseDC(None, screen);
        pixels
    };
    for pixel in rgba.chunks_exact_mut(4) {
        pixel.swap(0, 2);
        pixel[3] = 255;
    }
    rgba
}

#[test]
fn replacement_drag_hides_old_crop_and_actions_but_resize_keeps_them() {
    let mut surface = offscreen_surface(RawBgraImage {
        data: vec![255; 1920 * 1080 * 4],
        width: 1920,
        height: 1080,
        stride: 1920 * 4,
    });
    let start = PointI::new(1200, 200);
    surface.start = Some(start);
    surface.drawing = vec![start, PointI::new(700, 450)];
    surface.dragging = true;
    let preview = render_rgba(&surface);
    surface.dragging = false;
    let bounds = RectI::new(300, 350, 700, 350);
    surface.select_shape(bounds, None);
    assert!(!surface.action_panel_rect.is_empty());
    surface.dragging = true;
    assert!(render_rgba(&surface) == preview);
    surface.active_handle = Some(ResizeHandle::Se);
    assert_eq!(surface.visible_selection().unwrap().bounds, bounds);
}

fn ocr_row(y: i32, parts: &[(&str, i32, i32)]) -> OcrLine {
    let words: Vec<_> = parts.iter().map(|&(text, x, width)| OcrWord {
        text: text.into(),
        bounds: PixelBounds::new(x as f64, y as f64, width as f64, 24.0),
        space_before: Some(true),
        characters: None,
    }).collect();
    let left = words.first().unwrap().bounds.x;
    let right = words.last().unwrap().bounds.right();
    OcrLine {
        bounds: PixelBounds::new(left, y as f64, right - left, 24.0),
        text: sts_core::text::join_words(&words),
        words,
    }
}

fn sidebar_surface() -> SurfaceState {
    let mut s = offscreen_surface(RawBgraImage {
        data: vec![255; 1280 * 540 * 4],
        width: 1280,
        height: 540,
        stride: 1280 * 4,
    });
    // OCR merges controls in the player and text in the sidebar into one row.
    s.lines = vec![
        ocr_row(200, &[("Previous", 900, 80)]),
        ocr_row(300, &[("Player", 100, 60), ("Billie", 900, 48), ("Eilish", 954, 50)]),
        ocr_row(330, &[("1:42", 100, 40), ("CC", 700, 32), ("3:51", 844, 38),
                       ("Music", 900, 48), ("Video", 954, 50)]),
        ocr_row(360, &[("Channel", 900, 80)]),
    ];
    s.rebuild_text_targets();
    s
}

fn highlighted(s: &SurfaceState) -> Vec<(i32, i32)> {
    let mut positions = Vec::new();
    s.for_each_text_highlight(|r| positions.push((r.x, r.y)));
    positions.sort_unstable();
    positions
}

#[test]
fn sidebar_drag_skips_interleaved_controls_in_preview_and_result() {
    let mut s = sidebar_surface();
    let a = PointI::new(912, 315);
    let b = PointI::new(980, 343);
    for (start, end) in [(a, b), (b, a)] {
        s.begin_drag(start);
        s.drawing.push(end);
        let preview = highlighted(&s);
        assert_eq!(preview, [(900, 300), (900, 330), (954, 300), (954, 330)]);
        assert!(s.finish_drag(end));
        assert_eq!(highlighted(&s), preview);
        let sel = s.selection.as_ref().unwrap();
        assert_eq!(sel.text, "Billie Eilish\r\nMusic Video");
        assert_eq!(sel.bounds, RectI::new(896, 296, 112, 62));
    }
    s.begin_drag(a);
    assert!(s.finish_drag(PointI::new(997, 315)));
    assert_eq!(s.selection.as_ref().unwrap().text, "Billie Eilish");
}

#[test]
fn late_ocr_does_not_change_drag_or_undo_targets() {
    let mut s = sidebar_surface();
    let end = PointI::new(980, 343);
    s.begin_drag(PointI::new(910, 312));
    s.drawing.push(end);
    let preview = highlighted(&s);
    let new_word = PointI::new(920, 280);
    s.apply_final_ocr(OcrDocument {
        lines: vec![ocr_row(270, &[("New", 900, 48)]), ocr_row(330, &[("Extra", 736, 60)])],
        ..Default::default()
    });
    assert!(s.find_word_at(new_word, false).is_none());
    assert_eq!(highlighted(&s), preview);
    assert!(s.finish_drag(end));
    assert_eq!(highlighted(&s), preview);
    assert!(s.find_word_at(new_word, false).is_some());
    s.clear_selection();
    s.apply_final_ocr(OcrDocument {
        lines: vec![ocr_row(410, &[("More", 905, 40)])],
        ..Default::default()
    });
    s.undo();
    assert_eq!(highlighted(&s), preview);
}

#[test]
fn blank_space_and_ctrl_drags_do_not_snap_to_a_text_group() {
    let mut s = sidebar_surface();
    let start = PointI::new(860, 307);
    assert!(s.find_group_at(start, None).is_some());
    s.begin_drag(start);
    assert!(s.drag_word_start.is_none());
    assert!(s.finish_drag(PointI::new(1008, 325)));
    assert_eq!(s.selection.as_ref().unwrap().text, "Billie Eilish");
    s.force_crop = true;
    s.begin_drag(PointI::new(915, 309));
    assert!(s.finish_drag(PointI::new(983, 340)));
    let sel = s.selection.as_ref().unwrap();
    assert!(sel.selected_words.is_none());
    assert_eq!(sel.bounds, RectI::new(915, 309, 68, 31));
}

fn still(dir: &Path, scene: &str, index: usize, surface: &SurfaceState) {
    let rgba = render_rgba(surface);
    let (w, h) = (surface.width, surface.height);
    image::save_buffer(
        dir.join(format!("{scene}-{index}.png")),
        &rgba,
        w as u32,
        h as u32,
        image::ColorType::Rgba8,
    )
    .unwrap();
}

fn button_center(surface: &SurfaceState, action: ButtonAction) -> PointI {
    let button = surface
        .action_buttons
        .iter()
        .chain(&surface.qr_buttons)
        .find(|button| button.action == action)
        .unwrap();
    center(button.rect)
}

fn hover(surface: &mut SurfaceState, action: ButtonAction) -> PointI {
    let point = button_center(surface, action);
    surface.hover_btn = surface.hit_test_button(point);
    assert_eq!(surface.hover_btn, Some(action));
    point
}

fn capture_smart(dir: &Path, engine: &mut OcrEngine) {
    let mut surface = state(dir, "smart");
    let out = engine
        .recognize(
            &surface.frame,
            OcrOptions::default(),
            None,
            None,
            &AtomicBool::new(false),
        )
        .unwrap();
    surface.lines = out.document.lines;
    surface.rebuild_text_targets();
    let locate = |word: &str| {
        surface
            .hits
            .iter()
            .position(|hit| hit.word.text == word)
            .unwrap_or_else(|| panic!("Missing OCR word {word} in {:?}", surface.hits))
    };
    let eagle = locate("Eagle");
    let nebula = locate("Nebula");
    let start = center(surface.hits[eagle].word.bounds.to_rect_i32());
    let end = center(surface.hits[nebula].word.bounds.to_rect_i32());
    still(dir, "smart", 0, &surface);
    surface.select_words(eagle, eagle);
    still(dir, "smart", 1, &surface);
    surface.select_words(eagle, nebula);
    assert_eq!(surface.selection.as_ref().unwrap().text, "Eagle Nebula");
    still(dir, "smart", 2, &surface);
    let action = ButtonAction::CopyText;
    let button = hover(&mut surface, action);
    still(dir, "smart", 3, &surface);
    surface.copied_feedback = Some(action);
    still(dir, "smart", 4, &surface);
    targets(dir, "smart", [start, end, button]);
}

fn capture_qr(dir: &Path) {
    let mut surface = state(dir, "qr");
    let frame = &surface.frame;
    surface.qr_targets =
        sts_core::qr::find_qr_codes_bgra(&frame.data, frame.width, frame.height, frame.stride);
    assert!(!surface.qr_targets.is_empty(), "No QR code detected");
    surface.layout_toolbar();
    let point = center(surface.qr_targets[0].bounds);
    still(dir, "qr", 0, &surface);
    let target = surface.find_qr_at(point).unwrap();
    surface.select_qr(target);
    still(dir, "qr", 1, &surface);
    still(dir, "qr", 2, &surface);
    let action = ButtonAction::CopyQrContents;
    let button = hover(&mut surface, action);
    still(dir, "qr", 3, &surface);
    surface.copied_feedback = Some(action);
    still(dir, "qr", 4, &surface);
    targets(dir, "qr", [point, point, button]);
}

fn capture_lasso(dir: &Path, engine: &mut OcrEngine) {
    let mut surface = state(dir, "lasso");
    surface.set_mode(SelectionMode::Lasso);
    let points: Vec<[i32; 2]> =
        serde_json::from_slice(&std::fs::read(dir.join("lasso.json")).unwrap()).unwrap();
    assert_eq!(points.len(), 60);
    let points: Vec<PointI> = points.into_iter().map(|[x, y]| PointI::new(x, y)).collect();
    still(dir, "lasso", 0, &surface);
    surface.dragging = true;
    surface.start = Some(points[0]);
    for (index, &point) in points.iter().enumerate() {
        surface.drawing.push(point);
        still(dir, "lasso", index + 1, &surface);
    }
    surface.dragging = false;
    let bounds = lasso_bounds(&points, surface.width, surface.height);
    surface.select_shape(bounds, Some(points.clone()));
    surface.drawing.clear();
    surface.start = None;
    let crop = surface.frame.crop(bounds, Some(&points), true).unwrap();
    let out = engine
        .recognize(
            &crop,
            OcrOptions::default(),
            None,
            None,
            &AtomicBool::new(false),
        )
        .unwrap();
    let selection = surface.selection.as_mut().unwrap();
    selection.text = out.document.text.trim().to_string();
    selection.text_ready = true;
    still(dir, "lasso", 61, &surface);
    let action = ButtonAction::CopyImage;
    let button = hover(&mut surface, action);
    still(dir, "lasso", 62, &surface);
    surface.copied_feedback = Some(action);
    still(dir, "lasso", 63, &surface);
    targets(dir, "lasso", [points[0], *points.last().unwrap(), button]);
}

#[test]
#[ignore = "Requires local demo inputs and OCR runtime; writes video stills"]
fn capture_native_demo() {
    let dir = PathBuf::from(std::env::var_os("STS_DEMO_DIR").expect("Set STS_DEMO_DIR"));
    let rust_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let models_dir = rust_dir.join("../models/v6");
    let ort_dll = rust_dir.join("target/release/onnxruntime.dll");
    let mut engine = OcrEngine::init(&models_dir, Some(&ort_dll)).unwrap();
    capture_smart(&dir, &mut engine);
    capture_qr(&dir);
    capture_lasso(&dir, &mut engine);
}
