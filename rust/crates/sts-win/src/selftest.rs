use std::fs;
use std::ptr;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use sts_core::layout::{build_text_groups, group_at};
use sts_core::models::{OcrDocument, OcrLine, OcrWord, PixelBounds, PointI, RawBgraImage, RectI};
use sts_core::ocr::OcrOptions;
use sts_core::qr::find_qr_codes_bgra;
use sts_core::selection::{
    flatten, position_at, slice_range, tap_range, text_between,
    text_for_range, OcrHitIndex, OcrTextPosition, OcrTextRange,
};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{COLORREF, RECT};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, CreateFontW, CreateSolidBrush, DeleteDC, DeleteObject,
    DrawTextW, FillRect, GetDC, ReleaseDC, SelectObject, SetBkMode, SetTextColor, BITMAPINFO,
    BITMAPINFOHEADER, BI_RGB, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET,
    DEFAULT_PITCH, DIB_RGB_COLORS, DT_LEFT, DT_NOPREFIX, DT_SINGLELINE, DT_TOP, FW_NORMAL,
    OUT_DEFAULT_PRECIS, TRANSPARENT,
};

use crate::win_util::{private_memory_mb, to_wide};
use crate::worker;

/// Runs `--ocr-image-report <image_path> <report_json>`.
pub fn run_ocr_image_report(image_path: &str, report_path: &str) -> i32 {
    let cancel = Arc::new(AtomicBool::new(false));
    let mut results = serde_json::Map::new();
    let res: Result<(), String> = (|| {
        let bytes = fs::read(image_path).map_err(|e| format!("read {image_path}: {e}"))?;
        let start = Instant::now();
        let out = worker::recognize_encoded(
            &bytes,
            OcrOptions { max_side: 2048, include_characters: true, ..Default::default() },
            None,
            None,
            &cancel,
        )?;
        let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
        let words: usize = out.document.lines.iter().map(|l| l.words.len()).sum();
        results.insert(
            "screen".into(),
            json!({
                "words": words,
                "lines": out.document.lines.len(),
                "milliseconds": elapsed_ms,
                "dbNetMilliseconds": out.db_net_ms,
                "detectMilliseconds": out.detect_ms,
                "blocks": out.block_count,
                "text": out.document.text,
            }),
        );
        results.insert("passed".into(), Value::Bool(true));
        Ok(())
    })();

    if let Err(e) = res {
        results.insert("passed".into(), Value::Bool(false));
        results.insert("error".into(), Value::String(e));
    }

    worker::shutdown_worker();
    let body = serde_json::to_string_pretty(&Value::Object(results.clone())).unwrap_or_default();
    let _ = fs::write(report_path, body);
    if results.get("passed").and_then(Value::as_bool) == Some(true) { 0 } else { 1 }
}

/// Runs `--stage2-selftest <report_json>`.
pub fn run_stage2_selftest(report_path: &str) -> i32 {
    let cancel = Arc::new(AtomicBool::new(false));
    let mut results = serde_json::Map::new();

    let res: Result<(), String> = (|| {
        // 1. Basic English OCR + rectangle crop
        let sample = render_text_bgra(800, 180, &[("Arial", 49, 28, 45, "CIRCLE IMAGE TEXT")]);
        let crop_rect = RectI::from_ltrb(10, 20, 780, 155);
        let cropped = sample.crop(crop_rect, None, true)?;
        let rec_crop = worker::recognize_raw(
            &cropped,
            OcrOptions { max_side: 2048, include_characters: true, ..Default::default() },
            None,
            None,
            &cancel,
        )?;
        if !rec_crop.document.text.to_uppercase().contains("CIRCLE IMAGE TEXT") {
            return Err(format!("Rectangle OCR failed: {}", rec_crop.document.text));
        }
        results.insert("rectangleOcr".into(), json!({ "text": rec_crop.document.text }));

        let full = worker::recognize_raw(
            &sample,
            OcrOptions { max_side: 2048, include_characters: true, ..Default::default() },
            None,
            None,
            &cancel,
        )?;
        if !full.document.text.to_uppercase().contains("CIRCLE IMAGE TEXT") {
            return Err(format!("Screen OCR failed: {}", full.document.text));
        }
        if full.document.lines.iter().flat_map(|l| &l.words).any(|w| w.bounds.width <= 0.0) {
            return Err("OCR returned a word without a hit target.".into());
        }
        results.insert("screenOcr".into(), json!({
            "text": full.document.text,
            "words": full.document.lines.iter().map(|l| l.words.len()).sum::<usize>()
        }));

        // 2. Multilingual Chinese + English + smart tap ranges
        let mixed = render_text_bgra(
            1200,
            300,
            &[
                ("Microsoft YaHei", 38, 35, 35, "搜索屏幕上的中文文字"),
                ("Microsoft YaHei", 38, 35, 125, "English and 中文 on the same screen"),
            ],
        );
        let mixed_doc = worker::recognize_raw(
            &mixed,
            OcrOptions { max_side: 2048, include_characters: true, ..Default::default() },
            None,
            None,
            &cancel,
        )?
        .document;
        let mixed_hits = flatten(&mixed_doc);
        let mixed_groups = build_text_groups(&mixed_hits);
        if !mixed_groups.iter().any(|g| g.text.contains("搜索屏幕上的中文文字"))
            || !mixed_groups.iter().any(|g| g.text.contains("English and 中文 on the same screen"))
        {
            let texts: Vec<_> = mixed_groups.iter().map(|g| g.text.clone()).collect();
            return Err(format!("Mixed-language OCR or text grouping failed: {}", texts.join(" | ")));
        }
        results.insert(
            "multilingualAuto".into(),
            json!(mixed_groups.iter().map(|g| g.text.clone()).collect::<Vec<_>>()),
        );

        let chinese_group = mixed_groups
            .iter()
            .find(|g| g.text.contains("搜索屏幕上的中文文字"))
            .ok_or("Missing Chinese group")?;
        let single_idx = chinese_group
            .word_indices
            .iter()
            .copied()
            .find(|&i| mixed_hits[i].word.text == "索")
            .ok_or("Missing Chinese char '索'")?;
        let single_range = tap_range(&mixed_hits, chinese_group, Some(single_idx), false)
            .ok_or("Smart tap did not return range for Chinese char")?;
        if text_between(&mixed_hits, single_range.0, single_range.1) != "索" {
            return Err("Smart tap did not select one Chinese character.".into());
        }
        let mixed_group = mixed_groups
            .iter()
            .find(|g| g.text.contains("English and 中文"))
            .ok_or("Missing mixed group")?;
        let eng_idx = mixed_group
            .word_indices
            .iter()
            .copied()
            .find(|&i| mixed_hits[i].word.text == "g")
            .ok_or("Missing Latin char 'g' in mixed line")?;
        let eng_range = tap_range(&mixed_hits, mixed_group, Some(eng_idx), false)
            .ok_or("Smart tap did not return range for Latin word in mixed text")?;
        if text_between(&mixed_hits, eng_range.0, eng_range.1) != "English" {
            return Err(format!(
                "Smart tap did not select 'English' in mixed text: got '{}'",
                text_between(&mixed_hits, eng_range.0, eng_range.1)
            ));
        }
        let zh_pair: Vec<usize> = mixed_group
            .word_indices
            .iter()
            .copied()
            .filter(|&i| mixed_hits[i].word.text == "中" || mixed_hits[i].word.text == "文")
            .collect();
        if zh_pair.len() != 2 || text_between(&mixed_hits, zh_pair[0], zh_pair[1]) != "中文" {
            return Err("Drag range did not select Chinese phrase '中文'.".into());
        }
        results.insert("preciseMixedSelection".into(), json!({ "character": "索", "latinWord": "English", "chinesePhrase": "中文" }));

        // 3. Adjacent wrapped desktop icon labels
        let icon_doc = OcrDocument {
            text: String::new(),
            lines: vec![
                OcrLine {
                    text: "Bambu Slime Rancher".into(),
                    bounds: PixelBounds::new(145.0, 130.0, 197.0, 20.0),
                    words: vec![
                        OcrWord { text: "Bambu".into(), bounds: PixelBounds::new(145.0, 130.0, 58.0, 20.0), characters: None, space_before: Some(false) },
                        OcrWord { text: "Slime".into(), bounds: PixelBounds::new(232.0, 130.0, 45.0, 20.0), characters: None, space_before: Some(true) },
                        OcrWord { text: "Rancher".into(), bounds: PixelBounds::new(282.0, 130.0, 60.0, 20.0), characters: None, space_before: Some(true) },
                    ],
                },
                OcrLine {
                    text: "Studio 2".into(),
                    bounds: PixelBounds::new(146.0, 157.0, 147.0, 20.0),
                    words: vec![
                        OcrWord { text: "Studio".into(), bounds: PixelBounds::new(146.0, 157.0, 57.0, 20.0), characters: None, space_before: Some(false) },
                        OcrWord { text: "2".into(), bounds: PixelBounds::new(281.0, 157.0, 12.0, 20.0), characters: None, space_before: Some(true) },
                    ],
                },
            ],
        };
        let icon_hits = flatten(&icon_doc);
        let icon_groups = build_text_groups(&icon_hits);
        let bambu = group_at(&icon_groups, &icon_hits, PointI::new(170, 140));
        let slime = group_at(&icon_groups, &icon_hits, PointI::new(255, 140));
        if icon_groups.len() != 2
            || bambu.map(|i| icon_groups[i].text.as_str()) != Some("Bambu Studio")
            || slime.map(|i| icon_groups[i].text.as_str()) != Some("Slime Rancher 2")
            || bambu != group_at(&icon_groups, &icon_hits, PointI::new(173, 168))
            || slime != group_at(&icon_groups, &icon_hits, PointI::new(286, 168))
        {
            return Err(format!(
                "Adjacent wrapped icon labels grouped incorrectly: {:?}",
                icon_groups.iter().map(|g| &g.text).collect::<Vec<_>>()
            ));
        }
        if tap_range(&icon_hits, &icon_groups[bambu.unwrap()], Some(0), false).is_some() {
            return Err("Wrapped desktop label should select as one block.".into());
        }
        results.insert("adjacentIconLabels".into(), json!(icon_groups.iter().map(|g| &g.text).collect::<Vec<_>>()));

        // 4. 10-word sentence separation
        let sentence = "one two three four five six seven eight nine ten";
        let word_sample = render_text_bgra(1100, 90, &[("Arial", 28, 20, 15, sentence)]);
        let sentence_doc = worker::recognize_raw(
            &word_sample,
            OcrOptions { max_side: 2048, include_characters: true, ..Default::default() },
            None,
            None,
            &cancel,
        )?
        .document;
        let sentence_hits = flatten(&sentence_doc);
        let got_words: Vec<&str> = sentence_hits.iter().map(|h| h.word.text.as_str()).collect();
        let expected_words: Vec<&str> = sentence.split(' ').collect();
        if got_words != expected_words {
            return Err(format!("Separate words mismatch: {:?}", got_words));
        }
        let sentence_groups = build_text_groups(&sentence_hits);
        let fourth = sentence_groups.iter().find(|g| g.word_indices.contains(&3)).ok_or("Missing 4th word group")?;
        if tap_range(&sentence_hits, fourth, Some(3), false) != Some((3, 3))
            || text_between(&sentence_hits, 3, 5) != "four five six"
        {
            return Err("Smart word selection expanded beyond intended words.".into());
        }
        results.insert("separateWordTargets".into(), json!(sentence_hits.len()));

        // 5. Colon-separated labels + char slicing + OcrHitIndex
        let account_number = "123456789123456789";
        let labels = render_text_bgra(
            900,
            360,
            &[
                ("Tahoma", 28, 20, 10, &format!("CLABE: {account_number}")),
                ("Arial", 24, 20, 75, &format!("CLABE:{account_number}")),
                ("Arial", 30, 20, 140, "ORDER:ABC123"),
                ("Arial", 30, 20, 205, "12:30"),
                ("Arial", 30, 20, 270, "https://example.com"),
            ],
        );
        let label_doc = worker::recognize_raw(
            &labels,
            OcrOptions { max_side: 2048, include_characters: true, ..Default::default() },
            None,
            None,
            &cancel,
        )?
        .document;
        let label_hits = flatten(&label_doc);
        let label_groups = build_text_groups(&label_hits);
        if label_doc.lines.len() != 5 {
            return Err(format!("Label OCR returned {} lines: {}", label_doc.lines.len(), label_doc.text));
        }
        for line_idx in [0usize, 1usize] {
            let val_indices: Vec<usize> = (0..label_hits.len())
                .filter(|&i| label_hits[i].line_index == line_idx && label_hits[i].word.text == account_number)
                .collect();
            if val_indices.len() != 1 {
                return Err(format!("Label and account number share hit target on line {line_idx}: {}", label_doc.text));
            }
            let vi = val_indices[0];
            let grp = label_groups.iter().find(|g| g.word_indices.contains(&vi)).ok_or("Missing label group")?;
            for precise in [false, true] {
                let r = tap_range(&label_hits, grp, Some(vi), precise).ok_or("Missing tap range")?;
                if text_between(&label_hits, r.0, r.1) != account_number {
                    return Err("Tapping account number included its label.".into());
                }
            }
        }
        let line2_words: Vec<&str> = label_doc.lines[2].words.iter().map(|w| w.text.as_str()).collect();
        let line3_words: Vec<&str> = label_doc.lines[3].words.iter().map(|w| w.text.as_str()).collect();
        let line4_words: Vec<&str> = label_doc.lines[4].words.iter().map(|w| w.text.as_str()).collect();
        if label_doc.lines[1].text != format!("CLABE:{account_number}")
            || line2_words != vec!["ORDER:", "ABC123"]
            || line3_words != vec!["12:30"]
            || line4_words != vec!["https://example.com"]
        {
            return Err(format!("Colon-separated text changed unexpectedly: {}", label_doc.text));
        }
        // Character slicing check on account number
        let num_idx = (0..label_hits.len())
            .find(|&i| label_hits[i].line_index == 1 && label_hits[i].word.text == account_number)
            .ok_or("Missing account number hit")?;
        let chars = label_hits[num_idx].word.characters.as_deref().ok_or("Missing character boxes on account number")?;
        let b2 = chars[2].bounds.to_rect_i32();
        let b7 = chars[7].bounds.to_rect_i32();
        let p_start = position_at(&label_hits, num_idx, PointI::new(b2.x + b2.width / 2, b2.y + b2.height / 2));
        let p_end = position_at(&label_hits, num_idx, PointI::new(b7.x + b7.width / 2, b7.y + b7.height / 2));
        let range = OcrTextRange::between(p_start, p_end);
        let sliced_words = slice_range(&label_hits, range);
        let sliced = text_for_range(&label_hits, range, &sliced_words);
        if sliced != "345678" {
            return Err(format!("Character slice mismatch: expected '345678', got '{sliced}'"));
        }
        let hit_idx = OcrHitIndex::new(&label_hits);
        let found = hit_idx.word_at(&label_hits, PointI::new(b2.x + b2.width / 2, b2.y + b2.height / 2), false);
        if found != Some(num_idx) {
            return Err(format!("OcrHitIndex did not find account number word: got {:?}", found));
        }
        let _ = slice_range(&label_hits, OcrTextRange::between(
            OcrTextPosition { word_index: num_idx, character_index: 0 },
            OcrTextPosition { word_index: num_idx, character_index: 3 },
        ));
        results.insert("colonSeparatedSelection".into(), json!({ "accountNumber": account_number, "charSlice": sliced }));

        // 6. Lasso polygon crop masking (transparent outside + white outside)
        let solid = RawBgraImage {
            data: vec![200u8; 100 * 100 * 4],
            width: 100,
            height: 100,
            stride: 400,
        };
        let poly = vec![PointI::new(20, 20), PointI::new(80, 20), PointI::new(80, 80), PointI::new(20, 80)];
        let lasso_rect = RectI::new(10, 10, 80, 80);
        let masked_trans = solid.crop(lasso_rect, Some(&poly), false)?;
        let corner_alpha = masked_trans.data[3]; // pixel (0,0) = world (10,10), outside polygon
        let center_idx = (40 * masked_trans.stride) + 40 * 4; // world (50,50), inside polygon
        let center_alpha = masked_trans.data[center_idx + 3];
        if corner_alpha != 0 || center_alpha != 255 {
            return Err(format!("Lasso transparent mask wrong: corner_a={corner_alpha}, center_a={center_alpha}"));
        }
        let masked_white = solid.crop(lasso_rect, Some(&poly), true)?;
        if masked_white.data[0] != 255 || masked_white.data[1] != 255 || masked_white.data[2] != 255 {
            return Err("Lasso white outside fill failed.".into());
        }
        results.insert("lassoMasking".into(), Value::Bool(true));

        // 7. QR code detection
        let qr_img = sts_core::qr::encode_qr_bgra("https://github.com/SulkBash/ScreenToSearch", 240)?;
        let found_qrs = find_qr_codes_bgra(&qr_img.data, qr_img.width, qr_img.height, qr_img.stride);
        if !found_qrs.iter().any(|q| q.text == "https://github.com/SulkBash/ScreenToSearch") {
            return Err(format!("QR detection failed, found: {:?}", found_qrs));
        }
        results.insert("qrDetection".into(), json!({ "count": found_qrs.len(), "text": found_qrs[0].text }));

        // 8. Live multi-monitor Win32 BitBlt + CreateDIBSection screen capture
        let cap_start = Instant::now();
        match crate::capture::capture_all_monitors(PointI::new(0, 0)) {
            Ok(frames) if !frames.is_empty() && frames[0].image.width > 0 && frames[0].image.height > 0 => {
                let cap_ms = cap_start.elapsed().as_secs_f64() * 1000.0;
                results.insert("screenCapture".into(), json!({
                    "monitors": frames.len(),
                    "primaryWidth": frames[0].image.width,
                    "primaryHeight": frames[0].image.height,
                    "milliseconds": cap_ms
                }));
            }
            Err(e) if std::env::var_os("CI").is_some() => {
                results.insert("screenCapture".into(), json!({ "skippedInHeadlessCi": e }));
            }
            Ok(_) => return Err("Live monitor capture returned empty frame.".into()),
            Err(e) => return Err(format!("Live monitor capture failed: {e}")),
        }

        results.insert("passed".into(), Value::Bool(true));
        Ok(())
    })();

    if let Err(e) = res {
        results.insert("passed".into(), Value::Bool(false));
        results.insert("error".into(), Value::String(e));
    }

    worker::shutdown_worker();
    let body = serde_json::to_string_pretty(&Value::Object(results.clone())).unwrap_or_default();
    let _ = fs::write(report_path, body);
    if results.get("passed").and_then(Value::as_bool) == Some(true) { 0 } else { 1 }
}

/// Runs `--ocr-lifecycle-selftest <report_json>`.
pub fn run_ocr_lifecycle_selftest(report_path: &str) -> i32 {
    let mut results = serde_json::Map::new();
    let res: Result<(), String> = (|| {
        if worker::is_worker_loaded() {
            return Err("OCR worker loaded before first use.".into());
        }
        results.insert("initiallyUnloaded".into(), Value::Bool(true));

        let sample = render_text_bgra(800, 180, &[("Arial", 49, 28, 45, "CIRCLE IMAGE TEXT")]);
        let opts = OcrOptions { max_side: 2048, include_characters: true, ..Default::default() };

        let run_once = || -> Result<f64, String> {
            let start = Instant::now();
            let cancel = Arc::new(AtomicBool::new(false));
            let out = worker::recognize_raw(&sample, opts, None, None, &cancel)?;
            if !out.document.text.to_uppercase().contains("CIRCLE IMAGE TEXT") {
                return Err(format!("OCR failed: {}", out.document.text));
            }
            Ok(start.elapsed().as_secs_f64() * 1000.0)
        };

        let cold_ms = run_once()?;
        results.insert("coldMilliseconds".into(), json!(cold_ms));
        if !worker::is_worker_loaded() {
            return Err("OCR worker was not retained for reuse.".into());
        }
        let warm_ms = run_once()?;
        results.insert("warmMilliseconds".into(), json!(warm_ms));

        let canceled = Arc::new(AtomicBool::new(true));
        match worker::recognize_raw(&sample, opts, None, None, &canceled) {
            Err(e) if e == "CANCELED" => {
                results.insert("cancellation".into(), Value::Bool(true));
            }
            _ => return Err("Canceled OCR request was accepted.".into()),
        }

        results.insert("loadedPrivateMB".into(), json!(private_memory_mb()));
        std::thread::sleep(Duration::from_secs(62));
        if worker::is_worker_loaded() {
            return Err("OCR worker was not released after 60s inactivity.".into());
        }
        results.insert("releasedAfterIdle".into(), Value::Bool(true));
        results.insert("idlePrivateMB".into(), json!(private_memory_mb()));

        let reload_ms = run_once()?;
        results.insert("reloadMilliseconds".into(), json!(reload_ms));
        results.insert("passed".into(), Value::Bool(true));
        Ok(())
    })();

    if let Err(e) = res {
        results.insert("passed".into(), Value::Bool(false));
        results.insert("error".into(), Value::String(e));
    }

    worker::shutdown_worker();
    let body = serde_json::to_string_pretty(&Value::Object(results.clone())).unwrap_or_default();
    let _ = fs::write(report_path, body);
    if results.get("passed").and_then(Value::as_bool) == Some(true) { 0 } else { 1 }
}

fn render_text_bgra(width: i32, height: i32, items: &[(&str, i32, i32, i32, &str)]) -> RawBgraImage {
    let w = width as usize;
    let h = height as usize;
    let stride = w * 4;
    let mut data = vec![255u8; h * stride];

    unsafe {
        let screen_dc = GetDC(None);
        let mem_dc = CreateCompatibleDC(Some(screen_dc));
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut std::ffi::c_void = ptr::null_mut();
        if let Ok(hbmp) = CreateDIBSection(Some(mem_dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0) {
            let old_bmp = SelectObject(mem_dc, hbmp.into());
            let white_br = CreateSolidBrush(COLORREF(0x00FF_FFFF));
            let full = RECT { left: 0, top: 0, right: width, bottom: height };
            FillRect(mem_dc, &full, white_br);
            let _ = DeleteObject(white_br.into());
            let _ = SetBkMode(mem_dc, TRANSPARENT);
            let _ = SetTextColor(mem_dc, COLORREF(0x0000_0000));

            for &(face, px, x, y, text) in items {
                let face_w = to_wide(face);
                let font = CreateFontW(
                    -px,
                    0,
                    0,
                    0,
                    FW_NORMAL.0 as i32,
                    0,
                    0,
                    0,
                    DEFAULT_CHARSET,
                    OUT_DEFAULT_PRECIS,
                    CLIP_DEFAULT_PRECIS,
                    CLEARTYPE_QUALITY,
                    DEFAULT_PITCH.0 as u32,
                    PCWSTR(face_w.as_ptr()),
                );
                let old_f = SelectObject(mem_dc, font.into());
                let mut r = RECT { left: x, top: y, right: width, bottom: height };
                let mut wide = to_wide(text);
                if wide.len() > 1 {
                    let wlen = wide.len() - 1;
                    let _ = DrawTextW(
                        mem_dc,
                        &mut wide[..wlen],
                        &mut r,
                        DT_LEFT | DT_TOP | DT_SINGLELINE | DT_NOPREFIX,
                    );
                }
                SelectObject(mem_dc, old_f);
                let _ = DeleteObject(font.into());
            }

            ptr::copy_nonoverlapping(bits as *const u8, data.as_mut_ptr(), data.len());
            for px in data.chunks_exact_mut(4) {
                px[3] = 255;
            }
            SelectObject(mem_dc, old_bmp);
            let _ = DeleteObject(hbmp.into());
        }
        let _ = DeleteDC(mem_dc);
        ReleaseDC(None, screen_dc);
    }

    RawBgraImage { data, width: width as u32, height: height as u32, stride }
}
