pub mod cal_rec_boxes;
pub mod geometry;
pub mod preprocess;
mod recovery;
#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
mod cpu;
#[cfg(test)]
mod rounding_bench;
#[cfg(test)]
mod latency_bench;

use std::borrow::Cow;
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

use ort::environment::Environment;
use ort::ep::CPU;
use ort::session::builder::GraphOptimizationLevel;
use ort::session::{RunOptions, Session};
use ort::value::TensorRef;
use rayon::prelude::*;

use crate::models::{OcrCharacter, OcrDocument, OcrLine, OcrWord, PixelBounds, PointI, RawBgraImage, RectI};
use crate::ocr::cal_rec_boxes::{build_word_boxes, TextLine, WordBox};
use crate::ocr::geometry::{
    dilate_binary_3x3, find_outer_contours, get_mini_box, get_score_fast, sort_boxes_reading_order,
    unclip_box,
};
use crate::ocr::preprocess::{
    letterbox, build_norm_lut, get_rotate_crop_image, normalize_bgra_to_chw,
    resize_bgra, resize_within_bounds, CropContext, ScaleParam,
};
use crate::text;

static ORT_ENV: OnceLock<Result<Environment, String>> = OnceLock::new();

// Use ORT's built-in arena only on the tested CPU backend. Some targets
// disable arenas even when requested, making the shrink run option invalid.
const CPU_ARENA: bool = cfg!(all(target_os = "windows", target_arch = "x86_64"));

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

struct PreparedInput<'a> {
    image: Cow<'a, RawBgraImage>,
    scale: ScaleParam,
    letterbox_top: i32,
    bound_ratio_w: f32,
    bound_ratio_h: f32,
    origin_w: i32,
    origin_h: i32,
}

impl PreparedInput<'_> {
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

#[derive(Debug, Clone, Copy, Default)]
pub struct OcrInitConfig {
    pub hardware_acceleration: bool,
}

impl OcrInitConfig {
    pub fn from_env() -> Self {
        let hw = std::env::var("SCREEN_TO_SEARCH_HW_ACCEL")
            .ok()
            .is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes" | "on"));
        Self { hardware_acceleration: hw }
    }
}

enum Detector {
    Standard(Session),
    #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
    Optimized(Box<cpu::Pipeline>),
}

pub struct OcrEngine {
    det: Detector,
    rec_pool: Vec<Session>,
    keys: Vec<String>,
    norm_lut: [[f32; 256]; 3],
    provider_name: &'static str,
}

impl OcrEngine {
    pub fn init(models_dir: &Path, ort_dylib: Option<&Path>) -> Result<Self, String> {
        Self::init_with_config(models_dir, ort_dylib, OcrInitConfig::from_env())
    }

    pub fn execution_provider(&self) -> &'static str {
        self.provider_name
    }

    /// Whether this engine selected the specialized Windows CPU detector.
    pub fn uses_optimized_detector(&self) -> bool {
        match self.det {
            Detector::Standard(_) => false,
            #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
            Detector::Optimized(_) => true,
        }
    }

    pub fn init_with_config(
        models_dir: &Path,
        ort_dylib: Option<&Path>,
        config: OcrInitConfig,
    ) -> Result<Self, String> {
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

            #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
            cpu::record_runtime(
                ort_dylib.filter(|p| p.is_file())
                    .or_else(|| env_dylib.as_deref().filter(|p| p.is_file()))
                    .or(beside_exe.as_deref()),
            );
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

        let build_det_cpu = || -> Result<Session, String> {
            Session::builder(env)
                .map_err(|e| format!("det builder: {e}"))?
                .with_execution_providers([CPU::default().with_arena_allocator(CPU_ARENA).build()])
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

        let build_det = || -> Result<(Detector, &'static str), String> {
            if config.hardware_acceleration {
                #[cfg(target_os = "windows")]
                {
                    let dml_attempt = (|| -> Result<Session, String> {
                        Session::builder(env)
                            .map_err(|e| e.to_string())?
                            .with_execution_providers([
                                ort::ep::DirectML::default().build().error_on_failure(),
                                CPU::default().with_arena_allocator(false).build(),
                            ])
                            .map_err(|e| e.to_string())?
                            .with_optimization_level(GraphOptimizationLevel::Level3)
                            .map_err(|e| e.to_string())?
                            .with_parallel_execution(false)
                            .map_err(|e| e.to_string())?
                            .with_intra_threads(cores)
                            .map_err(|e| e.to_string())?
                            .with_inter_threads(1)
                            .map_err(|e| e.to_string())?
                            .with_memory_pattern(false)
                            .map_err(|e| e.to_string())?
                            .with_config_entry("session.intra_op.allow_spinning", "0")
                            .map_err(|e| e.to_string())?
                            .with_config_entry("session.inter_op.allow_spinning", "0")
                            .map_err(|e| e.to_string())?
                            .commit_from_memory(&det_bytes)
                            .map_err(|e| e.to_string())
                    })();
                    if let Ok(sess) = dml_attempt {
                        return Ok((Detector::Standard(sess), "DirectML"));
                    }
                }
                #[cfg(target_os = "macos")]
                {
                    let coreml_attempt = (|| -> Result<Session, String> {
                        Session::builder(env)
                            .map_err(|e| e.to_string())?
                            .with_execution_providers([
                                ort::ep::CoreML::default()
                                    .with_compute_units(ort::ep::coreml::ComputeUnits::CPUAndNeuralEngine)
                                    .build()
                                    .error_on_failure(),
                                CPU::default().with_arena_allocator(false).build(),
                            ])
                            .map_err(|e| e.to_string())?
                            .with_optimization_level(GraphOptimizationLevel::Level3)
                            .map_err(|e| e.to_string())?
                            .with_intra_threads(cores)
                            .map_err(|e| e.to_string())?
                            .with_inter_threads(1)
                            .map_err(|e| e.to_string())?
                            .with_memory_pattern(false)
                            .map_err(|e| e.to_string())?
                            .with_config_entry("session.intra_op.allow_spinning", "0")
                            .map_err(|e| e.to_string())?
                            .with_config_entry("session.inter_op.allow_spinning", "0")
                            .map_err(|e| e.to_string())?
                            .commit_from_memory(&det_bytes)
                            .map_err(|e| e.to_string())
                    })();
                    if let Ok(sess) = coreml_attempt {
                        return Ok((Detector::Standard(sess), "CoreML"));
                    }
                }
            }
            #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
            if let Some(fast) = cpu::Pipeline::try_new(env, &det_bytes, cores) {
                return Ok((Detector::Optimized(fast), "CPU"));
            }
            Ok((Detector::Standard(build_det_cpu()?), "CPU"))
        };

        let build_rec = || -> Result<Session, String> {
            Session::builder(env)
                .map_err(|e| format!("rec builder: {e}"))?
                .with_execution_providers([CPU::default().with_arena_allocator(CPU_ARENA).build()])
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
        let ((det, provider_name), rec_pool, keys) = std::thread::scope(|s| -> Result<((Detector, &'static str), Vec<Session>, Vec<String>), String> {
            let det_h = s.spawn(build_det);
            let keys_h = s.spawn(|| load_keys(&keys_path));
            let rec_handles: Vec<_> = (0..rec_workers).map(|_| s.spawn(build_rec)).collect();

            let det_pair = det_h.join().map_err(|_| "det init panicked".to_string())??;
            let keys = keys_h.join().map_err(|_| "keys init panicked".to_string())??;
            let mut pool = Vec::with_capacity(rec_workers);
            for h in rec_handles {
                pool.push(h.join().map_err(|_| "rec init panicked".to_string())??);
            }
            Ok((det_pair, pool, keys))
        })?;

        let norm_lut = build_norm_lut([127.5, 127.5, 127.5], [127.5, 127.5, 127.5]);

        Ok(Self { det, rec_pool, keys, norm_lut, provider_name })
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

        // On 4K / 5K / ultrawide screens, shrinking the entire frame to max_side=2048 can lose small
        // 9-11pt UI text. Run an instant native-resolution pass around the cursor first (Wave 0) when
        // streaming is enabled, then detect across overlapping high-res tiles so small text stays sharp.
        let use_high_res_tiles = options.max_side > 0 && (src.width > 2400 || src.height > 2000);
        if use_high_res_tiles {
            if let (Some(fp), Some(cb)) = (focus, on_partial.as_mut()) {
                let frame = RectI::new(0, 0, src.width as i32, src.height as i32);
                let focus_rect = RectI::new(fp.x - 640, fp.y - 360, 1280, 720).intersect(frame);
                if focus_rect.width >= 64 && focus_rect.height >= 64 {
                    if let Ok(focus_crop) = src.crop(focus_rect, None, false) {
                        let focus_opts = OcrOptions { max_side: 1280, ..options };
                        if let Ok(mut focus_out) = self.recognize_single_pass(&focus_crop, focus_opts, None, None, cancel) {
                            if !focus_out.document.lines.is_empty() && !cancel.load(Ordering::Relaxed) {
                                offset_document(&mut focus_out.document, focus_rect.x as f64, focus_rect.y as f64);
                                cb(focus_out.document);
                            }
                        }
                    }
                }
                if cancel.load(Ordering::Relaxed) {
                    return Err("CANCELED".into());
                }
            }

            let boxes = self.detect_boxes_tiled(src, options, cancel)?;
            let db_net_ms = start.elapsed().as_secs_f32() * 1000.0;
            if cancel.load(Ordering::Relaxed) {
                return Err("CANCELED".into());
            }

            let identity_prep = PreparedInput {
                image: Cow::Borrowed(src),
                scale: ScaleParam {
                    src_width: src.width as i32,
                    src_height: src.height as i32,
                    dst_width: src.width as i32,
                    dst_height: src.height as i32,
                    scale_width: 1.0,
                    scale_height: 1.0,
                },
                letterbox_top: 0,
                bound_ratio_w: 1.0,
                bound_ratio_h: 1.0,
                origin_w: src.width as i32,
                origin_h: src.height as i32,
            };
            return self.recognize_detected_boxes(
                &identity_prep,
                boxes,
                options,
                focus,
                on_partial,
                cancel,
                start,
                db_net_ms,
            );
        }

        // A small native-resolution pass can make a word selectable long before
        // the full CPU detector finishes. Never merge its guesses into the final scan.
        if self.provider_name == "CPU" && options.max_side >= 1280
            && let (Some(fp), Some(cb)) = (focus, on_partial.as_mut())
            && let Some(rect) = preview_rect(src.width, src.height, fp)
        {
            if let Ok(doc) = self.cursor_preview(src, rect, fp, options, cancel)
                && !doc.lines.is_empty() && !cancel.load(Ordering::Relaxed)
            {
                cb(doc);
            }
            if cancel.load(Ordering::Relaxed) {
                return Err("CANCELED".into());
            }
        }
        let mut result = self.recognize_single_pass(src, options, focus, on_partial, cancel)?;
        result.detect_ms = start.elapsed().as_secs_f32() * 1000.0;
        Ok(result)
    }

    fn cursor_preview(
        &mut self, src: &RawBgraImage, rect: RectI, fp: PointI,
        options: OcrOptions, cancel: &AtomicBool,
    ) -> Result<OcrDocument, String> {
        let crop = src.crop(rect, None, false)?;
        let prep = prepare_input(&crop, rect.width);
        let start = Instant::now();
        let mut boxes = self.detect_boxes(&prep, options, cancel)?;
        let local = PointI::new(fp.x - rect.x, fp.y - rect.y);
        boxes.retain(|(quad, _)| {
            let b = quad_rect(quad);
            b.inflate(32, 16).contains_pt(local.x, local.y)
                && (rect.x == 0 || b.x > 4)
                && (rect.y == 0 || b.y > 4)
                && (rect.right() == src.width as i32 || b.right() < rect.width - 4)
                && (rect.bottom() == src.height as i32 || b.bottom() < rect.height - 4)
        });
        if boxes.is_empty() || cancel.load(Ordering::Relaxed) {
            return Ok(OcrDocument::default());
        }
        let mut doc = self.recognize_detected_boxes(
            &prep, boxes, options, None, None, cancel, start, 0.0,
        )?.document;
        offset_document(&mut doc, rect.x as f64, rect.y as f64);
        Ok(doc)
    }

    /// Detect the entire frame once, then stream the nearest recognized
    /// words while the remaining crops finish. Used by the Windows worker.
    pub fn recognize_single_pass(
        &mut self,
        src: &RawBgraImage,
        options: OcrOptions,
        focus: Option<PointI>,
        on_partial: Option<&mut dyn FnMut(OcrDocument)>,
        cancel: &AtomicBool,
    ) -> Result<OcrOutcome, String> {
        if cancel.load(Ordering::Relaxed) {
            return Err("CANCELED".into());
        }
        let start = Instant::now();
        let mut prep = prepare_input(src, options.max_side);
        let boxes = if recovery::needs_padding(prep.scale, options.max_side) {
            let (padded, scale) = recovery::padded(&prep.image);
            prep.scale = scale;
            self.detect_frame(&padded, scale, options, cancel, true)?
        } else {
            self.detect_input(&prep, options, cancel, true)?
        };
        let db_net_ms = start.elapsed().as_secs_f32() * 1000.0;
        if cancel.load(Ordering::Relaxed) {
            return Err("CANCELED".into());
        }

        self.recognize_detected_boxes(&prep, boxes, options, focus, on_partial, cancel, start, db_net_ms)
    }

    #[allow(clippy::too_many_arguments)]
    fn recognize_detected_boxes(
        &mut self,
        prep: &PreparedInput,
        boxes: Vec<([PointI; 4], f32)>,
        options: OcrOptions,
        focus: Option<PointI>,
        mut on_partial: Option<&mut dyn FnMut(OcrDocument)>,
        cancel: &AtomicBool,
        start: Instant,
        db_net_ms: f32,
    ) -> Result<OcrOutcome, String> {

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
            if crops.iter().filter(|c| c.3 >= 0.0).count() > PRIORITY_WAVE + 2 {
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
                        if recovery::accepts(tl, crops[idx].3) && passes_filter(&block, options.text_score) {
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
                if recovery::accepts(tl, crops[i].3) && passes_filter(&block, options.text_score) {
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
        self.detect_input(prep, options, cancel, false)
    }

    fn detect_input(
        &mut self,
        prep: &PreparedInput,
        options: OcrOptions,
        cancel: &AtomicBool,
        refine_labels: bool,
    ) -> Result<Vec<([PointI; 4], f32)>, String> {
        let dst_w = prep.scale.dst_width as u32;
        let dst_h = prep.scale.dst_height as u32;
        if (prep.image.width, prep.image.height) == (dst_w, dst_h) {
            return self.detect_frame(&prep.image, prep.scale, options, cancel, refine_labels);
        }
        let resized = resize_bgra(&prep.image, dst_w, dst_h);
        self.detect_frame(&resized, prep.scale, options, cancel, refine_labels)
    }

    #[cfg(test)]
    fn detect_resized(
        &mut self,
        resized: &RawBgraImage,
        scale: ScaleParam,
        options: OcrOptions,
        cancel: &AtomicBool,
    ) -> Result<Vec<([PointI; 4], f32)>, String> {
        self.detect_frame(resized, scale, options, cancel, false)
    }

    fn detect_frame(
        &mut self,
        resized: &RawBgraImage,
        scale: ScaleParam,
        options: OcrOptions,
        cancel: &AtomicBool,
        refine_labels: bool,
    ) -> Result<Vec<([PointI; 4], f32)>, String> {
        let tensor = normalize_bgra_to_chw(resized, &self.norm_lut);

        if cancel.load(Ordering::Relaxed) {
            return Err("CANCELED".into());
        }

        let run;
        let outputs = match &mut self.det {
            Detector::Standard(session) => {
                let input_ref = TensorRef::from_array_view(tensor.view())
                    .map_err(|e| format!("det tensor: {e}"))?;
                if CPU_ARENA && self.provider_name == "CPU" {
                    run = cpu_options()?;
                    session.run_with_options(ort::inputs![input_ref], &run)
                } else {
                    session.run(ort::inputs![input_ref])
                }.map_err(|e| format!("det run: {e}"))?
            }
            #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
            Detector::Optimized(pipeline) => {
                let mut tensor = tensor;
                pipeline.run(
                    tensor.as_slice_mut().ok_or("Non-contiguous detector input")?,
                    resized.height as usize,
                    resized.width as usize,
                    cancel,
                )?
            }
        };
        let (_, pred_slice) = outputs[0]
            .try_extract_tensor::<f32>()
            .map_err(|e| format!("det extract: {e}"))?;

        let rows = resized.height as usize;
        let cols = resized.width as usize;
        let pixel_count = rows * cols;
        if pred_slice.len() != pixel_count {
            return Err("Unexpected detector map size".into());
        }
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
                let x = ((clip_box[j].x / scale.scale_width) as i32).clamp(0, scale.src_width);
                let y = ((clip_box[j].y / scale.scale_height) as i32).clamp(0, scale.src_height);
                quad[j] = PointI::new(x, y);
            }
            boxes.push((quad, score));
        }

        if refine_labels && options.max_side > 0 && !cancel.load(Ordering::Relaxed) {
            recovery::refine(&mut boxes, resized, pred_slice, scale);
        }
        sort_boxes_reading_order(&mut boxes);
        Ok(boxes)
    }

    fn detect_boxes_tiled(
        &mut self,
        src: &RawBgraImage,
        options: OcrOptions,
        cancel: &AtomicBool,
    ) -> Result<Vec<([PointI; 4], f32)>, String> {
        let w = src.width as i32;
        let h = src.height as i32;
        let cols = ((w + 2199) / 2200).clamp(1, 3);
        let rows = ((h + 1599) / 1600).clamp(1, 2);
        let overlap = 160;
        let tile_w = (w + overlap * (cols - 1) + cols - 1) / cols;
        let tile_h = (h + overlap * (rows - 1) + rows - 1) / rows;
        let tile_opts = OcrOptions { max_side: 1600, ..options };

        let mut all_boxes: Vec<([PointI; 4], f32)> = Vec::new();
        for ry in 0..rows {
            let y0 = if ry == rows - 1 { (h - tile_h).max(0) } else { ry * (tile_h - overlap) };
            let th = tile_h.min(h - y0);
            for cx in 0..cols {
                if cancel.load(Ordering::Relaxed) {
                    return Err("CANCELED".into());
                }
                let x0 = if cx == cols - 1 { (w - tile_w).max(0) } else { cx * (tile_w - overlap) };
                let tw = tile_w.min(w - x0);
                let rect = RectI::new(x0, y0, tw, th);
                let Ok(tile_img) = src.crop(rect, None, false) else {
                    continue;
                };
                let prep = prepare_input(&tile_img, tile_opts.max_side);
                let tile_boxes = self.detect_boxes(&prep, tile_opts, cancel)?;
                for (mut quad, score) in tile_boxes {
                    prep.map_quad(&mut quad);
                    for p in &mut quad {
                        p.x = (p.x + x0).clamp(0, w);
                        p.y = (p.y + y0).clamp(0, h);
                    }
                    all_boxes.push((quad, score));
                }
            }
        }

        let mut deduped = dedup_tiled_boxes(all_boxes);
        sort_boxes_reading_order(&mut deduped);
        Ok(deduped)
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

fn cpu_options() -> Result<RunOptions, String> {
    // Reuse scratch buffers across layers, then release unused arena regions
    // at the end of each call instead of retaining the largest scan per worker.
    let mut opts = RunOptions::new().map_err(|e| e.to_string())?;
    opts.set("memory.enable_memory_arena_shrinkage", "cpu:0").map_err(|e| e.to_string())?;
    Ok(opts)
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

    let tensor = normalize_bgra_to_chw(&resized, norm_lut);
    let input_ref = TensorRef::from_array_view(tensor.view())
        .map_err(|e| format!("rec tensor: {e}"))?;
    let run;
    let outputs = if CPU_ARENA {
        run = cpu_options()?;
        session.run_with_options(ort::inputs![input_ref], &run)
    } else {
        session.run(ort::inputs![input_ref])
    }.map_err(|e| format!("rec run: {e}"))?;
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

fn prepare_input(origin: &RawBgraImage, max_side: i32) -> PreparedInput<'_> {
    let (bounded, bound_ratio_w, bound_ratio_h) = if max_side <= 0 {
        let (image, rw, rh) = resize_within_bounds(origin, 30, 2000);
        (Cow::Owned(image), rw, rh)
    } else {
        (Cow::Borrowed(origin), 1.0, 1.0)
    };
    let (letterboxed, letterbox_top) = letterbox(bounded, 8.0, 30);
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

fn is_vertical_line(line: &OcrLine) -> bool {
    if line.words.len() < 2 {
        return false;
    }
    if line.bounds.height <= line.bounds.width * 1.5 {
        return false;
    }
    let mut min_cx = f64::INFINITY;
    let mut max_cx = f64::NEG_INFINITY;
    let mut min_cy = f64::INFINITY;
    let mut max_cy = f64::NEG_INFINITY;
    for w in &line.words {
        let cx = w.bounds.x + w.bounds.width * 0.5;
        let cy = w.bounds.y + w.bounds.height * 0.5;
        min_cx = min_cx.min(cx);
        max_cx = max_cx.max(cx);
        min_cy = min_cy.min(cy);
        max_cy = max_cy.max(cy);
    }
    (max_cy - min_cy) > (max_cx - min_cx) * 1.3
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

    // Separate genuinely vertical text columns from horizontal rows so vertical CJK columns
    // are never scrambled together horizontally.
    let mut vertical_lines: Vec<OcrLine> = Vec::new();
    let mut horiz_lines: Vec<OcrLine> = Vec::with_capacity(lines.len());
    for mut line in lines {
        if is_vertical_line(&line) {
            line.words.sort_by(|a, b| {
                (a.bounds.y + a.bounds.height * 0.5).total_cmp(&(b.bounds.y + b.bounds.height * 0.5))
            });
            line.text = text::join_words(line.words.iter());
            vertical_lines.push(line);
        } else {
            horiz_lines.push(line);
        }
    }

    horiz_lines.sort_by(|a, b| {
        (a.bounds.y + a.bounds.height * 0.5)
            .total_cmp(&(b.bounds.y + b.bounds.height * 0.5))
    });

    let mut rows: Vec<Vec<OcrLine>> = Vec::new();
    for line in horiz_lines {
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

            let row_is_rtl = text::is_predominantly_rtl(parts.iter().map(|(w, _)| w.text.as_str()));
            if row_is_rtl {
                let visual: Vec<(&str, f64)> = parts
                    .iter()
                    .map(|(w, _)| (w.text.as_str(), w.bounds.x + w.bounds.width * 0.5))
                    .collect();
                let order = text::order_rtl_visual_indices(&visual);
                let mut reordered = Vec::with_capacity(parts.len());
                let mut slots: Vec<Option<(OcrWord, bool)>> = parts.into_iter().map(Some).collect();
                for idx in order {
                    if let Some(item) = slots[idx].take() {
                        reordered.push(item);
                    }
                }
                parts = reordered;
            } else {
                parts.sort_by(|a, b| a.0.bounds.x.total_cmp(&b.0.bounds.x));
            }

            let mut words: Vec<OcrWord> = Vec::with_capacity(parts.len());
            for (mut word, first_in_block) in parts {
                if let Some(prev) = words.last() {
                    let gap = if row_is_rtl {
                        (prev.bounds.x - word.bounds.right())
                            .max(word.bounds.x - prev.bounds.right())
                    } else {
                        word.bounds.x - prev.bounds.right()
                    };
                    let height = prev.bounds.height.min(word.bounds.height);
                    let separate_latin = prev.text.len() > 1
                        && word.text.len() > 1
                        && prev.text.bytes().all(|b| b.is_ascii_alphabetic())
                        && word.text.bytes().all(|b| b.is_ascii_alphabetic());
                    if row_is_rtl {
                        word.space_before = Some(true);
                    } else if first_in_block {
                        word.space_before = Some(separate_latin || gap >= (height * 0.15).max(2.0));
                    } else if word.space_before == Some(false)
                        && separate_latin && gap >= (height * 0.70).max(4.0)
                    {
                        // A long blank interval can separate two icon labels even
                        // when the decoder omitted a space inside a single box.
                        word.space_before = Some(true);
                    }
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

    if !vertical_lines.is_empty() {
        // Order side-by-side vertical CJK columns right-to-left (traditional vertical reading order);
        // non-CJK vertical lines order left-to-right.
        let any_cjk = vertical_lines.iter().any(|l| text::contains_cjk(&l.text));
        vertical_lines.sort_by(|a, b| {
            let y_overlap = (a.bounds.bottom().min(b.bounds.bottom()) - a.bounds.y.max(b.bounds.y)).max(0.0);
            let min_h = a.bounds.height.min(b.bounds.height).max(1.0);
            if y_overlap / min_h >= 0.35 {
                if any_cjk {
                    b.bounds.x.total_cmp(&a.bounds.x)
                } else {
                    a.bounds.x.total_cmp(&b.bounds.x)
                }
            } else {
                a.bounds.y.total_cmp(&b.bounds.y)
            }
        });
        merged.extend(vertical_lines);
    }

    if merged.iter().all(|l| !is_vertical_line(l)) {
        merged.sort_by(|a, b| a.bounds.y.total_cmp(&b.bounds.y));
    }
    let full_text = merged
        .iter()
        .map(|l| l.text.as_str())
        .collect::<Vec<_>>()
        .join("\r\n");
    OcrDocument { text: full_text, lines: merged }
}

fn preview_rect(width: u32, height: u32, focus: PointI) -> Option<RectI> {
    // Multiples of 32 avoid interpolation. Shift at screen edges instead of
    // clipping the window, keeping the detector input size constant.
    let (w, h) = (width as i32, height as i32);
    if w < 640 || h < 160 || w as i64 * (h as i64) < 900_000
        || !RectI::new(0, 0, w, h).contains_pt(focus.x, focus.y) {
        return None;
    }
    Some(RectI::new(
        (focus.x - 320).clamp(0, w - 640),
        (focus.y - 80).clamp(0, h - 160),
        640, 160,
    ))
}

fn offset_document(doc: &mut OcrDocument, dx: f64, dy: f64) {
    for line in &mut doc.lines {
        line.bounds = line.bounds.offset(dx, dy);
        for word in &mut line.words {
            word.bounds = word.bounds.offset(dx, dy);
            if let Some(chars) = &mut word.characters {
                for ch in chars {
                    ch.bounds = ch.bounds.offset(dx, dy);
                }
            }
        }
    }
}

fn quad_rect(q: &[PointI; 4]) -> RectI {
    let l = q.iter().map(|p| p.x).min().unwrap_or(0);
    let t = q.iter().map(|p| p.y).min().unwrap_or(0);
    let r = q.iter().map(|p| p.x).max().unwrap_or(0);
    let b = q.iter().map(|p| p.y).max().unwrap_or(0);
    RectI::from_ltrb(l, t, r, b)
}

fn dedup_tiled_boxes(mut boxes: Vec<([PointI; 4], f32)>) -> Vec<([PointI; 4], f32)> {
    // Prefer larger, higher-confidence boxes when a seam splits or duplicates a line.
    boxes.sort_by(|a, b| {
        let ra = quad_rect(&a.0);
        let rb = quad_rect(&b.0);
        let aa = (ra.width as i64) * (ra.height as i64);
        let ab = (rb.width as i64) * (rb.height as i64);
        let sa = (a.1 as f64) * (aa as f64).sqrt();
        let sb = (b.1 as f64) * (ab as f64).sqrt();
        sb.total_cmp(&sa)
    });
    let mut kept: Vec<([PointI; 4], f32, RectI)> = Vec::with_capacity(boxes.len());
    for (quad, score) in boxes {
        let r = quad_rect(&quad);
        let area = (r.width as i64) * (r.height as i64);
        if area <= 0 {
            continue;
        }
        let dup = kept.iter().any(|(_, _, kr)| {
            let inter = kr.intersect(r);
            let ia = (inter.width as i64) * (inter.height as i64);
            if ia <= 0 {
                return false;
            }
            let k_area = (kr.width as i64) * (kr.height as i64);
            let min_a = area.min(k_area);
            let union_a = area + k_area - ia;
            ia * 100 >= min_a * 60 || (union_a > 0 && ia * 100 >= union_a * 45)
        });
        if !dup {
            kept.push((quad, score, r));
        }
    }
    kept.into_iter().map(|(q, s, _)| (q, s)).collect()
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
