pub mod cal_rec_boxes;
pub mod geometry;
pub mod preprocess;

use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

use ndarray::Array4;
use ort::environment::Environment;
use ort::ep::CPU;
use ort::session::builder::GraphOptimizationLevel;
use ort::session::Session;
use ort::value::TensorRef;
use rayon::prelude::*;

use crate::models::{OcrCharacter, OcrDocument, OcrLine, OcrWord, PixelBounds, PointI, RawBgraImage};
use crate::ocr::cal_rec_boxes::{build_word_boxes, TextLine, WordBox};
use crate::ocr::geometry::{
    dilate_binary_3x3, find_outer_contours, get_mini_box, get_score_fast, sort_boxes_reading_order,
    unclip_box,
};
use crate::ocr::preprocess::{
    apply_vertical_letterbox, build_norm_lut, get_rotate_crop_image, normalize_bgra_to_chw,
    resize_bgra, resize_within_bounds, CropContext, ScaleParam,
};
use crate::text;

static ORT_ENV: OnceLock<Result<Environment, String>> = OnceLock::new();

#[derive(Debug, Clone, Copy)]
pub struct OcrOptions {
    pub max_side: i32,
    pub include_characters: bool,
    pub box_thresh: f32,
    pub box_score_thresh: f32,
    pub unclip_ratio: f32,
    pub text_score: f32,
}

impl Default for OcrOptions {
    fn default() -> Self {
        Self {
            max_side: 0,
            include_characters: false,
            box_thresh: 0.3,
            box_score_thresh: 0.5,
            unclip_ratio: 1.6,
            text_score: 0.5,
        }
    }
}

#[derive(Debug, Clone)]
pub struct OcrOutcome {
    pub document: OcrDocument,
    pub db_net_ms: f32,
    pub detect_ms: f32,
    pub block_count: usize,
}

#[derive(Debug, Clone)]
struct TextBlock {
    text: String,
    chars: Vec<String>,
    char_scores: Vec<f32>,
    word_results: Option<Vec<WordBox>>,
}

struct PreparedInput {
    image: RawBgraImage,
    scale: ScaleParam,
    letterbox_top: i32,
    bound_ratio_w: f32,
    bound_ratio_h: f32,
    origin_w: i32,
    origin_h: i32,
}

impl PreparedInput {
    fn map_point(&self, p: &mut PointI) {
        let x = p.x as f32 * self.bound_ratio_w;
        let y = (p.y - self.letterbox_top) as f32 * self.bound_ratio_h;
        p.x = (x.round() as i32).clamp(0, self.origin_w);
        p.y = (y.round() as i32).clamp(0, self.origin_h);
    }

    fn map_quad(&self, pts: &mut [PointI; 4]) {
        for p in pts.iter_mut() {
            self.map_point(p);
        }
    }
}

pub struct OcrEngine {
    det: Session,
    rec_pool: Vec<Session>,
    keys: Vec<String>,
    norm_lut: [[f32; 256]; 3],
}

impl OcrEngine {
    pub fn init(models_dir: &Path, ort_dylib: Option<&Path>) -> Result<Self, String> {
        let env_res = ORT_ENV.get_or_init(|| {
            #[cfg(target_os = "windows")]
            const LIB_NAME: &str = "onnxruntime.dll";
            #[cfg(target_os = "macos")]
            const LIB_NAME: &str = "libonnxruntime.dylib";
            #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
            const LIB_NAME: &str = "libonnxruntime.so";

            let env_dylib = std::env::var_os("ORT_DYLIB_PATH").map(PathBuf::from);
            let beside_exe = std::env::current_exe()
                .ok()
                .and_then(|p| p.parent().map(|d| d.join(LIB_NAME)));

            let builder = if let Some(dylib) = ort_dylib.filter(|p| p.is_file()) {
                ort::init_from(dylib)
                    .map_err(|e| format!("Failed to load ONNX Runtime from {}: {e}", dylib.display()))?
            } else if let Some(dylib) = env_dylib.as_deref().filter(|p| p.is_file()) {
                ort::init_from(dylib)
                    .map_err(|e| format!("Failed to load ONNX Runtime from {}: {e}", dylib.display()))?
            } else if let Some(candidate) = beside_exe.as_deref().filter(|p| p.is_file()) {
                ort::init_from(candidate)
                    .map_err(|e| format!("Failed to load {}: {e}", candidate.display()))?
            } else {
                ort::init_from(LIB_NAME)
                    .map_err(|e| format!("Failed to load {LIB_NAME}: {e}"))?
            };
            builder.build().map_err(|e| format!("ORT env init: {e}"))
        });
        let env = env_res.as_ref().map_err(Clone::clone)?;

        let det_path = models_dir.join("PP-OCRv6_det_small.onnx");
        let rec_path = models_dir.join("PP-OCRv6_rec_small.onnx");
        let keys_path = models_dir.join("ppocrv6_small_dict.txt");

        let cores = (std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4) / 2).clamp(1, 8);
        let rec_workers = cores.clamp(1, 6);

        // Read model bytes once so parallel session init hits page-cached RAM instead of N file reads.
        let det_bytes = std::fs::read(&det_path)
            .map_err(|e| format!("Failed to read detector {}: {e}", det_path.display()))?;
        let rec_bytes = std::fs::read(&rec_path)
            .map_err(|e| format!("Failed to read recognizer {}: {e}", rec_path.display()))?;

        let build_det = || -> Result<Session, String> {
            Session::builder(env)
                .map_err(|e| format!("det builder: {e}"))?
                .with_execution_providers([CPU::default().with_arena_allocator(false).build()])
                .map_err(|e| format!("det ep: {e}"))?
                .with_optimization_level(GraphOptimizationLevel::Level3)
                .map_err(|e| format!("det opt: {e}"))?
                .with_intra_threads(cores)
                .map_err(|e| format!("det threads: {e}"))?
                .with_inter_threads(1)
                .map_err(|e| format!("det inter: {e}"))?
                .with_memory_pattern(false)
                .map_err(|e| format!("det mempat: {e}"))?
                .with_config_entry("session.intra_op.allow_spinning", "0")
                .map_err(|e| format!("det spin: {e}"))?
                .with_config_entry("session.inter_op.allow_spinning", "0")
                .map_err(|e| format!("det ispin: {e}"))?
                .commit_from_memory(&det_bytes)
                .map_err(|e| format!("Failed to load detector {}: {e}", det_path.display()))
        };

        let build_rec = || -> Result<Session, String> {
            Session::builder(env)
                .map_err(|e| format!("rec builder: {e}"))?
                .with_execution_providers([CPU::default().with_arena_allocator(false).build()])
                .map_err(|e| format!("rec ep: {e}"))?
                .with_optimization_level(GraphOptimizationLevel::Level3)
                .map_err(|e| format!("rec opt: {e}"))?
                .with_intra_threads(1)
                .map_err(|e| format!("rec threads: {e}"))?
                .with_inter_threads(1)
                .map_err(|e| format!("rec inter: {e}"))?
                .with_memory_pattern(false)
                .map_err(|e| format!("rec mempat: {e}"))?
                .with_config_entry("session.intra_op.allow_spinning", "0")
                .map_err(|e| format!("rec spin: {e}"))?
                .with_config_entry("session.inter_op.allow_spinning", "0")
                .map_err(|e| format!("rec ispin: {e}"))?
                .commit_from_memory(&rec_bytes)
                .map_err(|e| format!("Failed to load recognizer {}: {e}", rec_path.display()))
        };

        // Initialize detector, keys, and all recognizer worker sessions concurrently across cores.
        let (det, rec_pool, keys) = std::thread::scope(|s| -> Result<(Session, Vec<Session>, Vec<String>), String> {
            let det_h = s.spawn(build_det);
            let keys_h = s.spawn(|| load_keys(&keys_path));
            let rec_handles: Vec<_> = (0..rec_workers).map(|_| s.spawn(build_rec)).collect();

            let det = det_h.join().map_err(|_| "det init panicked".to_string())??;
            let keys = keys_h.join().map_err(|_| "keys init panicked".to_string())??;
            let mut pool = Vec::with_capacity(rec_workers);
            for h in rec_handles {
                pool.push(h.join().map_err(|_| "rec init panicked".to_string())??);
            }
            Ok((det, pool, keys))
        })?;

        let norm_lut = build_norm_lut([127.5, 127.5, 127.5], [127.5, 127.5, 127.5]);

        Ok(Self { det, rec_pool, keys, norm_lut })
    }

    pub fn default_models_dir() -> PathBuf {
        if let Some(dir) = std::env::var_os("SCREEN_TO_SEARCH_MODEL_DIR") {
            return PathBuf::from(dir);
        }
        if let Ok(exe) = std::env::current_exe() {
            if let Some(dir) = exe.parent() {
                let beside = dir.join("models").join("v6");
                if beside.is_dir() {
                    return beside;
                }
            }
        }
        PathBuf::from("models").join("v6")
    }

    pub fn recognize(
        &mut self,
        src: &RawBgraImage,
        options: OcrOptions,
        focus: Option<PointI>,
        mut on_partial: Option<&mut dyn FnMut(OcrDocument)>,
        cancel: &AtomicBool,
    ) -> Result<OcrOutcome, String> {
        if cancel.load(Ordering::Relaxed) {
            return Err("CANCELED".into());
        }

        let start = Instant::now();
        let prep = prepare_input(src, options.max_side);

        // 1. Detection
        let boxes = self.detect_boxes(&prep, options, cancel)?;
        let db_net_ms = start.elapsed().as_secs_f32() * 1000.0;
        if cancel.load(Ordering::Relaxed) {
            return Err("CANCELED".into());
        }

        // 2. Crop & rectify each detected line in parallel
        let crops: Vec<(RawBgraImage, CropContext, [PointI; 4], f32)> = boxes
            .into_par_iter()
            .filter_map(|(quad, score)| {
                get_rotate_crop_image(&prep.image, &quad).map(|(img, ctx)| (img, ctx, quad, score))
            })
            .collect();

        // 3. Recognize (cursor-first Wave 1 streaming when focus is provided on dense screens)
        const PRIORITY_WAVE: usize = 8;
        let total = crops.len();
        let mut text_lines: Vec<Option<TextLine>> = vec![None; total];

        if let (Some(fp), Some(cb)) = (focus, on_partial.as_mut()) {
            if total > PRIORITY_WAVE + 2 {
                let mut by_dist: Vec<usize> = (0..total).collect();
                let dists: Vec<i64> = crops
                    .iter()
                    .map(|(_, _, q, _)| {
                        let mut c = PointI::new(
                            (q[0].x + q[1].x + q[2].x + q[3].x) / 4,
                            (q[0].y + q[1].y + q[2].y + q[3].y) / 4,
                        );
                        prep.map_point(&mut c);
                        let dx = (c.x - fp.x) as i64;
                        let dy = (c.y - fp.y) as i64;
                        dx * dx + dy * dy
                    })
                    .collect();
                by_dist.sort_by_key(|&i| dists[i]);

                let wave1 = &by_dist[..PRIORITY_WAVE];
                self.recognize_subset(&crops, wave1, &mut text_lines, cancel)?;

                let mut partial_blocks = Vec::with_capacity(wave1.len());
                for &idx in wave1 {
                    if let Some(tl) = &text_lines[idx] {
                        let block = build_block(tl, &crops[idx].1, &prep, options.include_characters);
                        if passes_filter(&block, options.text_score) {
                            partial_blocks.push(block);
                        }
                    }
                }
                if !partial_blocks.is_empty() && !cancel.load(Ordering::Relaxed) {
                    cb(build_document(&partial_blocks));
                }

                let wave2 = &by_dist[PRIORITY_WAVE..];
                self.recognize_subset(&crops, wave2, &mut text_lines, cancel)?;
            } else {
                let all: Vec<usize> = (0..total).collect();
                self.recognize_subset(&crops, &all, &mut text_lines, cancel)?;
            }
        } else {
            let all: Vec<usize> = (0..total).collect();
            self.recognize_subset(&crops, &all, &mut text_lines, cancel)?;
        }

        if cancel.load(Ordering::Relaxed) {
            return Err("CANCELED".into());
        }

        let mut blocks = Vec::with_capacity(total);
        for i in 0..total {
            if let Some(tl) = &text_lines[i] {
                let block = build_block(tl, &crops[i].1, &prep, options.include_characters);
                if passes_filter(&block, options.text_score) {
                    blocks.push(block);
                }
            }
        }

        let doc = build_document(&blocks);
        let detect_ms = start.elapsed().as_secs_f32() * 1000.0;
        Ok(OcrOutcome {
            document: doc,
            db_net_ms,
            detect_ms,
            block_count: blocks.len(),
        })
    }

    fn detect_boxes(
        &mut self,
        prep: &PreparedInput,
        options: OcrOptions,
        cancel: &AtomicBool,
    ) -> Result<Vec<([PointI; 4], f32)>, String> {
        let dst_w = prep.scale.dst_width as u32;
        let dst_h = prep.scale.dst_height as u32;
        let resized = resize_bgra(&prep.image, dst_w, dst_h);
        let tensor = normalize_bgra_to_chw(&resized, &self.norm_lut);

        if cancel.load(Ordering::Relaxed) {
            return Err("CANCELED".into());
        }

        let input_ref = TensorRef::from_array_view(tensor.view())
            .map_err(|e| format!("det tensor: {e}"))?;
        let outputs = self
            .det
            .run(ort::inputs![input_ref])
            .map_err(|e| format!("det run: {e}"))?;
        let (_, pred_slice) = outputs[0]
            .try_extract_tensor::<f32>()
            .map_err(|e| format!("det extract: {e}"))?;

        let rows = dst_h as usize;
        let cols = dst_w as usize;
        let pixel_count = rows * cols;
        let mut thresh = vec![0u8; pixel_count];
        for i in 0..pixel_count {
            thresh[i] = if pred_slice[i] > options.box_thresh { 1 } else { 0 };
        }
        let dilated = dilate_binary_3x3(&thresh, rows, cols);
        let contours = find_outer_contours(&dilated, rows, cols);

        let mut boxes: Vec<([PointI; 4], f32)> = Vec::new();
        for contour in &contours {
            if contour.len() <= 2 {
                continue;
            }
            let Some((min_box, min_side, bw, bh)) = get_mini_box(contour) else {
                continue;
            };
            if min_side < 3.0 {
                continue;
            }
            let score = get_score_fast(contour, pred_slice, cols, rows);
            if score < options.box_score_thresh {
                continue;
            }
            let Some(unclipped) = unclip_box(&min_box, bw, bh, options.unclip_ratio) else {
                continue;
            };
            let Some((clip_box, clip_min_side, _, _)) = get_mini_box(&unclipped) else {
                continue;
            };
            if clip_min_side < 5.0 {
                continue;
            }
            let mut quad = [PointI::default(); 4];
            for j in 0..4 {
                let x = ((clip_box[j].x / prep.scale.scale_width) as i32).clamp(0, prep.scale.src_width);
                let y = ((clip_box[j].y / prep.scale.scale_height) as i32).clamp(0, prep.scale.src_height);
                quad[j] = PointI::new(x, y);
            }
            boxes.push((quad, score));
        }

        sort_boxes_reading_order(&mut boxes);
        Ok(boxes)
    }

    fn recognize_subset(
        &mut self,
        crops: &[(RawBgraImage, CropContext, [PointI; 4], f32)],
        indices: &[usize],
        output: &mut [Option<TextLine>],
        cancel: &AtomicBool,
    ) -> Result<(), String> {
        if indices.is_empty() {
            return Ok(());
        }
        // Longest-Processing-Time-First (LPT) parallel scheduling with batch-1 per worker:
        // widest lines start first so no straggler delays completion, zero right-padding waste,
        // and zero intra-op barrier overhead (each session uses 1 thread).
        let mut ordered = indices.to_vec();
        ordered.sort_by(|&a, &b| {
            let ra = crops[a].0.width as f32 / crops[a].0.height.max(1) as f32;
            let rb = crops[b].0.width as f32 / crops[b].0.height.max(1) as f32;
            rb.total_cmp(&ra)
        });

        let active_workers = self.rec_pool.len().min(ordered.len());
        if active_workers <= 1 {
            for &idx in &ordered {
                if cancel.load(Ordering::Relaxed) {
                    return Err("CANCELED".into());
                }
                let tl = recognize_single(
                    &mut self.rec_pool[0],
                    &crops[idx].0,
                    &self.keys,
                    &self.norm_lut,
                )?;
                output[idx] = Some(tl);
            }
            return Ok(());
        }

        let next_pos = AtomicUsize::new(0);
        let first_err: Mutex<Option<String>> = Mutex::new(None);
        let results: Mutex<Vec<(usize, TextLine)>> = Mutex::new(Vec::with_capacity(ordered.len()));
        let keys = &self.keys;
        let norm_lut = &self.norm_lut;

        std::thread::scope(|s| {
            for sess in self.rec_pool.iter_mut().take(active_workers) {
                let next_pos = &next_pos;
                let first_err = &first_err;
                let results = &results;
                let ordered = &ordered;
                s.spawn(move || {
                    loop {
                        if cancel.load(Ordering::Relaxed) {
                            let mut e = first_err.lock().unwrap();
                            if e.is_none() {
                                *e = Some("CANCELED".into());
                            }
                            return;
                        }
                        if first_err.lock().unwrap().is_some() {
                            return;
                        }
                        let pos = next_pos.fetch_add(1, Ordering::Relaxed);
                        if pos >= ordered.len() {
                            return;
                        }
                        let orig_idx = ordered[pos];
                        match recognize_single(sess, &crops[orig_idx].0, keys, norm_lut) {
                            Ok(tl) => {
                                results.lock().unwrap().push((orig_idx, tl));
                            }
                            Err(err) => {
                                let mut e = first_err.lock().unwrap();
                                if e.is_none() {
                                    *e = Some(err);
                                }
                                return;
                            }
                        }
                    }
                });
            }
        });

        if let Some(err) = first_err.into_inner().unwrap() {
            return Err(err);
        }
        for (orig_idx, tl) in results.into_inner().unwrap() {
            output[orig_idx] = Some(tl);
        }
        Ok(())
    }
}

fn recognize_single(
    session: &mut Session,
    crop: &RawBgraImage,
    keys: &[String],
    norm_lut: &[[f32; 256]; 3],
) -> Result<TextLine, String> {
    const DST_H: u32 = 48;
    let scale = DST_H as f32 / crop.height.max(1) as f32;
    let dst_w = ((crop.width as f32 * scale).ceil() as u32).max(1);
    let resized = resize_bgra(crop, dst_w, DST_H);

    let h = DST_H as usize;
    let w = dst_w as usize;
    let plane = h * w;
    let mut buf = vec![0.0f32; 3 * plane];
    let (p0, rest) = buf.split_at_mut(plane);
    let (p1, p2) = rest.split_at_mut(plane);
    let l0 = &norm_lut[0];
    let l1 = &norm_lut[1];
    let l2 = &norm_lut[2];

    for r in 0..h {
        let row_src = &resized.data[r * resized.stride..r * resized.stride + w * 4];
        let dst_row = r * w;
        let d0 = &mut p0[dst_row..dst_row + w];
        let d1 = &mut p1[dst_row..dst_row + w];
        let d2 = &mut p2[dst_row..dst_row + w];
        for c in 0..w {
            let px = c * 4;
            d0[c] = l0[row_src[px] as usize];
            d1[c] = l1[row_src[px + 1] as usize];
            d2[c] = l2[row_src[px + 2] as usize];
        }
    }

    let tensor = Array4::from_shape_vec((1, 3, h, w), buf)
        .map_err(|e| format!("rec shape: {e}"))?;
    let input_ref = TensorRef::from_array_view(tensor.view())
        .map_err(|e| format!("rec tensor: {e}"))?;
    let outputs = session
        .run(ort::inputs![input_ref])
        .map_err(|e| format!("rec run: {e}"))?;
    let (shape, data) = outputs[0]
        .try_extract_tensor::<f32>()
        .map_err(|e| format!("rec extract: {e}"))?;

    let timesteps = shape[1] as usize;
    let vocab = shape[2] as usize;
    let mut chars = Vec::with_capacity(timesteps.min(64));
    let mut scores = Vec::with_capacity(timesteps.min(64));
    let mut cols = Vec::with_capacity(timesteps.min(64));
    let mut last_index = 0usize;

    for t in 0..timesteps {
        let row = &data[t * vocab..(t + 1) * vocab];
        let (max_idx, max_val) = argmax_f32(row);
        if max_idx > 0 && max_idx < keys.len() && !(t > 0 && max_idx == last_index) {
            scores.push(max_val);
            chars.push(keys[max_idx].clone());
            cols.push(t as i32);
        }
        last_index = max_idx;
    }

    Ok(TextLine {
        chars,
        char_scores: scores,
        char_cols: cols,
        col_count: timesteps as i32,
        line_txt_len: timesteps as f32,
    })
}

#[inline]
fn argmax_f32(row: &[f32]) -> (usize, f32) {
    let mut best_i = 0usize;
    let mut best_v = f32::NEG_INFINITY;
    for (i, &v) in row.iter().enumerate() {
        if v > best_v {
            best_v = v;
            best_i = i;
        }
    }
    (best_i, best_v)
}

fn prepare_input(origin: &RawBgraImage, max_side: i32) -> PreparedInput {
    let (bounded, bound_ratio_w, bound_ratio_h) = if max_side <= 0 {
        resize_within_bounds(origin, 30, 2000)
    } else {
        (origin.clone(), 1.0, 1.0)
    };
    let (letterboxed, letterbox_top) = apply_vertical_letterbox(&bounded, 8.0, 30);
    let scale = if max_side > 0 {
        let orig_max = (origin.width as i32).max(origin.height as i32);
        let resize = max_side.min(orig_max);
        ScaleParam::for_max_side(letterboxed.width as i32, letterboxed.height as i32, resize)
    } else {
        ScaleParam::adaptive(letterboxed.width as i32, letterboxed.height as i32, 736)
    };
    PreparedInput {
        image: letterboxed,
        scale,
        letterbox_top,
        bound_ratio_w,
        bound_ratio_h,
        origin_w: origin.width as i32,
        origin_h: origin.height as i32,
    }
}

fn build_block(
    tl: &TextLine,
    ctx: &CropContext,
    prep: &PreparedInput,
    include_characters: bool,
) -> TextBlock {
    let mut word_results = build_word_boxes(tl, ctx, false, include_characters);
    if let Some(words) = &mut word_results {
        for w in words.iter_mut() {
            prep.map_quad(&mut w.box_points);
            if let Some(chars) = &mut w.characters {
                for ch in chars.iter_mut() {
                    prep.map_quad(&mut ch.box_points);
                }
            }
        }
    }
    let text: String = tl.chars.iter().map(String::as_str).collect();
    TextBlock {
        text,
        chars: tl.chars.clone(),
        char_scores: tl.char_scores.clone(),
        word_results,
    }
}

fn passes_filter(block: &TextBlock, text_score: f32) -> bool {
    if block.chars.is_empty() || block.text.trim().is_empty() {
        return false;
    }
    if text_score > 0.0 && !block.char_scores.is_empty() {
        let avg = block.char_scores.iter().sum::<f32>() / block.char_scores.len() as f32;
        if avg < text_score {
            return false;
        }
    }
    true
}

fn bounds_from_quad(pts: &[PointI; 4]) -> PixelBounds {
    let left = pts.iter().map(|p| p.x).min().unwrap_or(0) as f64;
    let right = pts.iter().map(|p| p.x).max().unwrap_or(0) as f64;
    let top = pts.iter().map(|p| p.y).min().unwrap_or(0) as f64;
    let bottom = pts.iter().map(|p| p.y).max().unwrap_or(0) as f64;
    PixelBounds::new(left, top, right - left, bottom - top)
}

fn char_bounds_from_quad(pts: &[PointI; 4]) -> PixelBounds {
    let b = bounds_from_quad(pts);
    PixelBounds::new(b.x, b.y, b.width.max(1.0), b.height.max(1.0))
}

fn same_row(a: PixelBounds, b: PixelBounds) -> bool {
    let overlap = (a.bottom().min(b.bottom()) - a.y.max(b.y)).max(0.0);
    let center_dist = ((a.y + a.height * 0.5) - (b.y + b.height * 0.5)).abs();
    overlap >= a.height.min(b.height) * 0.45 && center_dist <= a.height.max(b.height) * 0.7
}

fn build_document(blocks: &[TextBlock]) -> OcrDocument {
    let mut lines: Vec<OcrLine> = Vec::with_capacity(blocks.len());
    for block in blocks {
        let Some(wr) = &block.word_results else {
            continue;
        };
        let filtered: Vec<&WordBox> = wr
            .iter()
            .filter(|w| !w.text.trim().is_empty() && w.score >= 0.3)
            .collect();
        if filtered.is_empty() {
            continue;
        }
        let word_strs: Vec<&str> = filtered.iter().map(|w| w.text.as_str()).collect();
        let spaces = text::spaces_from_line(&block.text, &word_strs);

        let mut words = Vec::with_capacity(filtered.len());
        for (i, w) in filtered.iter().enumerate() {
            let mut characters = w.characters.as_ref().map(|cs| {
                cs.iter()
                    .map(|c| OcrCharacter {
                        text: c.text.clone(),
                        bounds: char_bounds_from_quad(&c.box_points),
                    })
                    .collect::<Vec<_>>()
            });
            if let Some(cs) = &characters {
                let joined: String = cs.iter().map(|c| c.text.as_str()).collect();
                if joined != w.text {
                    characters = None;
                }
            }
            words.push(OcrWord {
                text: w.text.clone(),
                bounds: bounds_from_quad(&w.box_points),
                space_before: spaces[i],
                characters,
            });
        }

        let left = words.iter().map(|w| w.bounds.x).fold(f64::INFINITY, f64::min);
        let top = words.iter().map(|w| w.bounds.y).fold(f64::INFINITY, f64::min);
        let right = words.iter().map(|w| w.bounds.right()).fold(f64::NEG_INFINITY, f64::max);
        let bottom = words.iter().map(|w| w.bounds.bottom()).fold(f64::NEG_INFINITY, f64::max);
        lines.push(OcrLine {
            text: block.text.clone(),
            bounds: PixelBounds::new(left, top, right - left, bottom - top),
            words,
        });
    }

    lines.sort_by(|a, b| {
        (a.bounds.y + a.bounds.height * 0.5)
            .total_cmp(&(b.bounds.y + b.bounds.height * 0.5))
    });

    let mut rows: Vec<Vec<OcrLine>> = Vec::new();
    for line in lines {
        if let Some(row) = rows.iter_mut().find(|r| same_row(r[0].bounds, line.bounds)) {
            row.push(line);
        } else {
            rows.push(vec![line]);
        }
    }

    let mut merged: Vec<OcrLine> = rows
        .into_iter()
        .map(|row| {
            let mut parts: Vec<(OcrWord, bool)> = row
                .into_iter()
                .flat_map(|line| {
                    line.words
                        .into_iter()
                        .enumerate()
                        .map(|(idx, w)| (w, idx == 0))
                })
                .collect();
            parts.sort_by(|a, b| a.0.bounds.x.total_cmp(&b.0.bounds.x));

            let mut words: Vec<OcrWord> = Vec::with_capacity(parts.len());
            for (mut word, first_in_block) in parts {
                if first_in_block && !words.is_empty() {
                    let prev = &words[words.len() - 1];
                    let gap = word.bounds.x - prev.bounds.right();
                    let threshold = (prev.bounds.height.min(word.bounds.height) * 0.15).max(2.0);
                    let separate_latin = prev.text.len() > 1
                        && word.text.len() > 1
                        && prev.text.bytes().all(|b| b.is_ascii_alphabetic())
                        && word.text.bytes().all(|b| b.is_ascii_alphabetic());
                    word.space_before = Some(separate_latin || gap >= threshold);
                }
                words.push(word);
            }
            let left = words.iter().map(|w| w.bounds.x).fold(f64::INFINITY, f64::min);
            let top = words.iter().map(|w| w.bounds.y).fold(f64::INFINITY, f64::min);
            let right = words.iter().map(|w| w.bounds.right()).fold(f64::NEG_INFINITY, f64::max);
            let bottom = words.iter().map(|w| w.bounds.bottom()).fold(f64::NEG_INFINITY, f64::max);
            let text = text::join_words(words.iter());
            OcrLine {
                text,
                bounds: PixelBounds::new(left, top, right - left, bottom - top),
                words,
            }
        })
        .collect();

    merged.sort_by(|a, b| a.bounds.y.total_cmp(&b.bounds.y));
    let full_text = merged
        .iter()
        .map(|l| l.text.as_str())
        .collect::<Vec<_>>()
        .join("\r\n");
    OcrDocument { text: full_text, lines: merged }
}

fn load_keys(path: &Path) -> Result<Vec<String>, String> {
    let file = File::open(path).map_err(|e| format!("Failed to open keys {}: {e}", path.display()))?;
    let reader = BufReader::new(file);
    let mut keys = vec!["#".to_string()];
    for line in reader.lines() {
        keys.push(line.map_err(|e| format!("keys read error: {e}"))?);
    }
    keys.push(" ".to_string());
    Ok(keys)
}
