use super::*;
use serde_json::json;
use std::io::Write;

#[test]
fn max_side_alignment() {
    for (w, h, limit, expected) in [
        (697, 342, 697, (672, 320)),
        (342, 697, 697, (320, 672)),
        (1366, 768, 1366, (1344, 768)),
        (1920, 1080, 1920, (1920, 1056)),
        (2048, 1152, 2048, (2048, 1152)),
        (3840, 2160, 2048, (2048, 1152)),
        (65, 31, 65, (64, 32)),
    ] {
        let s = ScaleParam::scaled(w, h, limit, true);
        assert_eq!((s.dst_width, s.dst_height), expected);
        assert_eq!(s.scale_width, expected.0 as f32 / w as f32);
        assert_eq!(s.scale_height, expected.1 as f32 / h as f32);
    }
    let s = ScaleParam::for_max_side(697, 342, 697);
    let expected = if cfg!(feature = "ocr-rounding") {
        (672, 320)
    } else {
        (640, 288)
    };
    assert_eq!((s.dst_width, s.dst_height), expected);
}

// Resize only when needed. Right/bottom padding keeps the original origin.
// Detector coordinates use the content scale, never the padded dimensions.
fn padded_input(src: &RawBgraImage, max_side: i32) -> (RawBgraImage, ScaleParam) {
    let ratio = (max_side as f64 / src.width.max(src.height) as f64).min(1.0);
    let w = (src.width as f64 * ratio).round().max(1.0) as u32;
    let h = (src.height as f64 * ratio).round().max(1.0) as u32;
    let width = w.next_multiple_of(32);
    let height = h.next_multiple_of(32);
    let scale = ScaleParam {
        src_width: src.width as i32,
        src_height: src.height as i32,
        dst_width: width as i32,
        dst_height: height as i32,
        scale_width: w as f32 / src.width as f32,
        scale_height: h as f32 / src.height as f32,
    };
    if (w, h) == (width, height) {
        return (resize_bgra(src, w, h), scale);
    }
    let resized;
    let content = if (w, h) == (src.width, src.height) {
        src
    } else {
        resized = resize_bgra(src, w, h);
        &resized
    };
    let stride = width as usize * 4;
    // Only BGR channels are read by detector normalization.
    let mut data = vec![128; stride * height as usize];
    let bytes = w as usize * 4;
    for y in 0..h as usize {
        let offset = y * content.stride;
        data[y * stride..y * stride + bytes].copy_from_slice(&content.data[offset..offset + bytes]);
    }
    (
        RawBgraImage {
            width,
            height,
            stride,
            data,
        },
        scale,
    )
}

#[test]
fn padding_preserves_origin_stride_and_scale() {
    let mut src = RawBgraImage {
        width: 33,
        height: 31,
        stride: 140,
        data: vec![17; 140 * 31],
    };
    src.data[30 * 140 + 32 * 4] = 42;
    let (img, s) = padded_input(&src, 2048);
    assert_eq!((img.width, img.height), (64, 32));
    assert_eq!((s.scale_width, s.scale_height), (1.0, 1.0));
    assert_eq!(img.data[0], 17);
    assert_eq!(img.data[30 * img.stride + 32 * 4], 42);
    assert_eq!(img.data[33 * 4], 128);
    assert_eq!(img.data[31 * img.stride], 128);
    let (_, s) = padded_input(&src, 32);
    assert_eq!((s.dst_width, s.dst_height), (32, 32));
    assert_eq!((s.src_width, s.src_height), (33, 31));
    assert_eq!(s.scale_width, 32.0 / 33.0);
    assert_eq!(s.scale_height, 30.0 / 31.0);
}

const VARIANTS: [&str; 3] = ["current", "floor", "padding"];
// Rotate through all six orders to spread first/last position effects.
const ORDERS: [[usize; 3]; 6] = [
    [0, 1, 2],
    [1, 2, 0],
    [2, 0, 1],
    [2, 1, 0],
    [1, 0, 2],
    [0, 2, 1],
];

// One detector invocation per trial. Decode and session startup are outside the timer.
#[test]
#[ignore = "Requires local models and benchmark fixtures. See benchmarks/ocr/ocr_rounding_fixture.ps1"]
fn benchmark_rounding() {
    assert!(!cfg!(debug_assertions), "use cargo test --release");
    let rust = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let base = rust.join("target/rounding-bench");
    let dir = base.join("padding");
    std::fs::create_dir_all(&dir).unwrap();
    let mut inputs: Vec<_> = std::fs::read_dir(base.join("inputs"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "png"))
        .collect();
    inputs.sort();
    assert!(!inputs.is_empty());
    let mut engine = OcrEngine::init(
        &rust.join("../models/v6"),
        Some(&rust.join("target/release/onnxruntime.dll")),
    )
    .unwrap();
    let mut log = File::create(dir.join("runs.jsonl")).unwrap();
    let opts = OcrOptions {
        max_side: 2048,
        include_characters: true,
        ..Default::default()
    };
    let cancel = AtomicBool::new(false);
    let rounds: usize = 20;
    let warmup: usize = 2;
    println!("Detector provider: {}", engine.execution_provider());
    for (case_index, path) in inputs.into_iter().enumerate() {
        let name = path.file_stem().unwrap().to_str().unwrap();
        let img = RawBgraImage::from_encoded(&std::fs::read(&path).unwrap()).unwrap();
        // Stay on the actual single-pass path. Larger displays normally tile.
        assert!(img.width <= 2400 && img.height <= 2000);
        let focus = PointI::new(img.width as i32 / 2, img.height as i32 / 2);
        let limit = opts.max_side.min(img.width.max(img.height) as i32);
        let mut reference: [Option<OcrDocument>; 3] = [None, None, None];
        for trial in 0..rounds + warmup {
            for (position, index) in ORDERS[(trial + case_index) % ORDERS.len()]
                .into_iter()
                .enumerate()
            {
                let variant = VARIANTS[index];
                let start = Instant::now();
                let mut prep = prepare_input(&img, opts.max_side);
                let boxes = if variant == "padding" {
                    let (padded, scale) = padded_input(&prep.image, opts.max_side);
                    prep.scale = scale;
                    engine.detect_resized(&padded, scale, opts, &cancel)
                } else {
                    prep.scale = ScaleParam::scaled(
                        prep.image.width as i32,
                        prep.image.height as i32,
                        limit,
                        variant == "floor",
                    );
                    engine.detect_boxes(&prep, opts, &cancel)
                }
                .unwrap();
                let s = prep.scale;
                let det = start.elapsed().as_secs_f64() * 1000.0;
                let count = boxes.len();
                let mut partial = None;
                let mut on_partial =
                    |_: OcrDocument| partial = Some(start.elapsed().as_secs_f64() * 1000.0);
                let out = engine
                    .recognize_detected_boxes(
                        &prep,
                        boxes,
                        opts,
                        Some(focus),
                        Some(&mut on_partial),
                        &cancel,
                        start,
                        det as f32,
                    )
                    .unwrap();
                let ms = start.elapsed().as_secs_f64() * 1000.0;
                if trial < warmup {
                    continue;
                }
                let first = reference[index].get_or_insert_with(|| out.document.clone());
                if trial == warmup {
                    std::fs::write(
                        dir.join(format!("{name}-{variant}.json")),
                        serde_json::to_vec(&out.document).unwrap(),
                    )
                    .unwrap();
                }
                writeln!(log, "{}", json!({
                    "case":name, "variant":variant, "trial":trial-warmup, "position":position, "provider":engine.execution_provider(),
                    "input":[img.width,img.height], "detector":[s.dst_width,s.dst_height], "boxes":count,
                    "detect_ms":det,"first_ms":partial.unwrap_or(ms), "total_ms":ms,
                    "stable": *first == out.document
                })).unwrap();
            }
        }
        println!("Finished {name}");
    }
}
