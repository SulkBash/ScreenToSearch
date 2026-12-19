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
    let frame = MonitorFrame {
        monitor: MonitorInfo {
            device_name: String::from("Offscreen capture"),
            bounds: RectI::new(0, 0, 1920, 1080),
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

fn still(dir: &Path, scene: &str, index: usize, surface: &SurfaceState) {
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
    surface.select_shape(bounds, Some(points.clone()), false);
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
