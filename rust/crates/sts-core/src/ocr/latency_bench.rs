use super::*;

#[test]
fn preview_stays_at_native_scale_even_at_screen_edges() {
    for (x, y) in [(0, 0), (1919, 1079), (977, 721), (12, 1024)] {
        let r = preview_rect(1920, 1080, PointI::new(x, y)).unwrap();
        assert!(r.contains_pt(x, y));
        assert!(r.x >= 0 && r.y >= 0 && r.right() <= 1920 && r.bottom() <= 1080);
        let scale = ScaleParam::for_max_side(r.width, r.height, r.width);
        assert_eq!((scale.scale_width, scale.scale_height), (1.0, 1.0));
    }
    assert!(preview_rect(1920, 1080, PointI::new(-1, 0)).is_none());
    assert!(preview_rect(800, 600, PointI::default()).is_none());
}

#[test]
fn detector_borrows_frames_and_respects_row_padding() {
    let mut packed = RawBgraImage {
        width: 64,
        height: 64,
        stride: 256,
        data: vec![255; 256 * 64],
    };
    for (i, p) in packed.data.chunks_exact_mut(4).enumerate() {
        p[1] = (i % 251) as u8;
    }
    let mut padded = RawBgraImage {
        width: 64,
        height: 64,
        stride: 272,
        data: vec![42; 272 * 64],
    };
    for (src, dst) in packed
        .data
        .chunks_exact(256)
        .zip(padded.data.chunks_exact_mut(272))
    {
        dst[..256].copy_from_slice(src);
    }
    let prep = prepare_input(&padded, 2048);
    assert!(matches!(prep.image, Cow::Borrowed(_)));
    let lut = build_norm_lut([127.5; 3], [127.5; 3]);
    assert_eq!(
        normalize_bgra_to_chw(&prep.image, &lut),
        normalize_bgra_to_chw(&packed, &lut)
    );
    assert_eq!(
        resize_bgra(&padded, 32, 32).data,
        resize_bgra(&packed, 32, 32).data
    );
}

// Compare detector settings independently. Always restore the recognizer LUT.
#[test]
#[ignore = "requires local OCR models, runtime and PNG fixtures"]
fn detector_settings() {
    let rust = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let base = rust.join("target/rounding-bench/inputs");
    let out = rust.join("target/detector-bench");
    std::fs::create_dir_all(&out).unwrap();
    let mut engine = OcrEngine::init_with_config(
        &rust.join("../models/v6"),
        Some(&rust.join("target/release/onnxruntime.dll")),
        OcrInitConfig::default(),
    )
    .unwrap();
    let normal = engine.norm_lut;
    // PaddleOCR configs/det/PP-OCRv6/PP-OCRv6_small_det.yml (BGR).
    let paddle = build_norm_lut(
        [0.485, 0.456, 0.406].map(|x| x * 255.0),
        [0.229, 0.224, 0.225].map(|x| x * 255.0),
    );
    let cancel = AtomicBool::new(false);
    for path in std::fs::read_dir(base)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|x| x == "png"))
    {
        let name = path.file_stem().unwrap().to_str().unwrap();
        let img = RawBgraImage::from_encoded(&std::fs::read(&path).unwrap()).unwrap();
        let prep = prepare_input(&img, 2048);
        for (variant, lut, box_thresh, box_score_thresh) in [
            ("current", normal, 0.3, 0.5),
            ("norm", paddle, 0.3, 0.5),
            ("thresholds", normal, 0.2, 0.45),
            ("both", paddle, 0.2, 0.45),
        ] {
            let opts = OcrOptions {
                max_side: 2048,
                include_characters: true,
                box_thresh,
                box_score_thresh,
                ..Default::default()
            };
            engine.norm_lut = lut;
            let boxes = engine.detect_boxes(&prep, opts, &cancel).unwrap();
            engine.norm_lut = normal;
            let result = engine
                .recognize_detected_boxes(
                    &prep,
                    boxes,
                    opts,
                    None,
                    None,
                    &cancel,
                    Instant::now(),
                    0.0,
                )
                .unwrap();
            std::fs::write(
                out.join(format!("{name}-{variant}.json")),
                serde_json::to_vec(&result.document).unwrap(),
            )
            .unwrap();
        }
    }
}

// Use the same PNG/TSV pairs as tools/ocr_rounding_fixture.ps1. Keep the first
// scan per size as a warmup. Each timed scan targets a different labeled region.
#[test]
#[ignore = "requires release build, local OCR models, runtime and PNG/TSV fixtures"]
fn cursor_latency() {
    assert!(!cfg!(debug_assertions));
    let rust = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let base = rust.join("target/rounding-bench");
    let out = rust.join("target/cursor-bench");
    std::fs::create_dir_all(&out).unwrap();
    let mut engine = OcrEngine::init_with_config(
        &rust.join("../models/v6"),
        Some(&rust.join("target/release/onnxruntime.dll")),
        OcrInitConfig::default(),
    )
    .unwrap();
    let mut inputs: Vec<_> = std::fs::read_dir(base.join("inputs"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|x| x == "png"))
        .collect();
    inputs.sort();
    assert!(!inputs.is_empty());
    let opts = OcrOptions {
        max_side: 2048,
        include_characters: true,
        ..Default::default()
    };
    let cancel = AtomicBool::new(false);
    for path in inputs {
        let name = path.file_stem().unwrap().to_str().unwrap();
        let img = RawBgraImage::from_encoded(&std::fs::read(&path).unwrap()).unwrap();
        let labels = std::fs::read_to_string(path.with_extension("tsv")).unwrap();
        let rows: Vec<_> = labels.trim_start_matches('\u{feff}').lines().collect();
        let mut reference = None;
        for trial in 0..=5 {
            let row = rows[(trial * rows.len() / 6).min(rows.len() - 1)];
            let mut fields = row.splitn(5, '\t');
            let [x, y, w, h]: [i32; 4] =
                std::array::from_fn(|_| fields.next().unwrap().parse().unwrap());
            let focus = PointI::new(x + w / 2, y + h / 2);
            let expected = fields.next().unwrap();
            let region = |doc: &OcrDocument| {
                let mut words: Vec<_> = doc
                    .lines
                    .iter()
                    .flat_map(|l| &l.words)
                    .filter(|word| {
                        let b = word.bounds;
                        (x as f64..(x + w) as f64).contains(&(b.x + b.width / 2.0))
                            && (y as f64..(y + h) as f64).contains(&(b.y + b.height / 2.0))
                    })
                    .collect();
                words.sort_by(|a, b| a.bounds.x.total_cmp(&b.bounds.x));
                words.iter().map(|w| w.text.as_str()).collect::<String>()
            };
            let start = Instant::now();
            let mut partials = Vec::new();
            let mut cb = |doc| partials.push((start.elapsed(), doc));
            let result = if std::env::var_os("STS_BENCH_SINGLE_PASS").is_some() {
                engine.recognize_single_pass(&img, opts, Some(focus), Some(&mut cb), &cancel)
            } else {
                engine.recognize(&img, opts, Some(focus), Some(&mut cb), &cancel)
            }
            .unwrap();
            let full = start.elapsed();
            let bytes = serde_json::to_vec(&result.document).unwrap();
            assert_eq!(
                &bytes,
                reference.get_or_insert_with(|| bytes.clone()),
                "{name}"
            );
            if trial == 0 {
                std::fs::write(out.join(format!("{name}.json")), bytes).unwrap();
                continue;
            }
            partials.push((full, result.document));
            let target = expected.split_whitespace().collect::<String>();
            let exact = partials.iter().find(|(_, d)| region(d) == target);
            println!(
                "{}",
                serde_json::json!({
                    "case":name, "trial":trial, "expected":target,
                    "first":region(&partials[0].1), "first_ms":partials[0].0.as_secs_f64()*1000.0,
                    "exact_ms":exact.map(|(t,_)| t.as_secs_f64()*1000.0),
                    "full_ms":full.as_secs_f64()*1000.0, "det_ms":result.db_net_ms
                })
            );
        }
    }
}
