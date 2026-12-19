use std::fs;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use sts_core::models::{OcrDocument, PointI, RawBgraImage};
use sts_core::ocr::{OcrEngine, OcrOptions};

const IDLE_SECONDS: u64 = 60;

#[derive(Serialize)]
struct HelperChar {
    text: String,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct HelperWord {
    text: String,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    line: [usize; 3],
    space_before: Option<bool>,
    characters: Vec<HelperChar>,
}

#[derive(Serialize)]
struct ServeResponse {
    #[serde(skip_serializing_if = "Option::is_none")]
    partial: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    words: Option<Vec<HelperWord>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct JsonRequest {
    path: Option<String>,
    raw_bytes: Option<usize>,
    width: Option<u32>,
    height: Option<u32>,
    stride: Option<usize>,
    format: Option<String>,
    focus: Option<[i32; 2]>,
    #[serde(default)]
    stream: bool,
    #[serde(default = "default_true")]
    include_characters: bool,
    #[serde(default = "default_max_side")]
    max_side: i32,
}

fn default_true() -> bool {
    true
}

fn default_max_side() -> i32 {
    2048
}

enum InputPayload {
    FilePath(String),
    RawFrame {
        bytes: Vec<u8>,
        width: u32,
        height: u32,
        stride: usize,
        format: String,
    },
    Invalid(String),
}

struct ServeJob {
    payload: InputPayload,
    focus: Option<PointI>,
    stream: bool,
    include_characters: bool,
    max_side: i32,
}

fn serialize_document(doc: &OcrDocument) -> Vec<HelperWord> {
    let mut out = Vec::new();
    for (line_idx, line) in doc.lines.iter().enumerate() {
        for word in &line.words {
            let characters = word
                .characters
                .as_deref()
                .unwrap_or(&[])
                .iter()
                .map(|c| HelperChar {
                    text: c.text.clone(),
                    x: c.bounds.x,
                    y: c.bounds.y,
                    width: c.bounds.width,
                    height: c.bounds.height,
                })
                .collect();
            out.push(HelperWord {
                text: word.text.clone(),
                x: word.bounds.x,
                y: word.bounds.y,
                width: word.bounds.width,
                height: word.bounds.height,
                line: [0, 0, line_idx],
                space_before: word.space_before,
                characters,
            });
        }
    }
    out
}

fn decode_payload(payload: InputPayload) -> Result<RawBgraImage, String> {
    match payload {
        InputPayload::Invalid(msg) => Err(msg),
        InputPayload::FilePath(path) => {
            let bytes = fs::read(&path).map_err(|e| format!("Failed to read {path}: {e}"))?;
            RawBgraImage::from_encoded(&bytes)
        }
        InputPayload::RawFrame {
            mut bytes,
            width,
            height,
            stride,
            format,
        } => {
            if width == 0 || height == 0 {
                return Err("Raw frame has zero dimensions.".into());
            }
            let fmt = format.to_ascii_lowercase();
            let w = width as usize;
            let h = height as usize;
            match fmt.as_str() {
                "bgra" => {
                    if stride < w * 4 || bytes.len() < h * stride {
                        return Err("Raw BGRA buffer is smaller than height * stride.".into());
                    }
                    Ok(RawBgraImage { data: bytes, width, height, stride })
                }
                "rgba" => {
                    if stride < w * 4 || bytes.len() < h * stride {
                        return Err("Raw RGBA buffer is smaller than height * stride.".into());
                    }
                    for y in 0..h {
                        let row = &mut bytes[y * stride..y * stride + w * 4];
                        for px in row.chunks_exact_mut(4) {
                            px.swap(0, 2);
                        }
                    }
                    Ok(RawBgraImage { data: bytes, width, height, stride })
                }
                "rgb" => {
                    if stride < w * 3 || bytes.len() < h * stride {
                        return Err("Raw RGB buffer is smaller than height * stride.".into());
                    }
                    let dst_stride = w * 4;
                    let mut bgra = vec![255u8; h * dst_stride];
                    for y in 0..h {
                        let src = &bytes[y * stride..y * stride + w * 3];
                        let dst = &mut bgra[y * dst_stride..(y + 1) * dst_stride];
                        for x in 0..w {
                            let si = x * 3;
                            let di = x * 4;
                            dst[di] = src[si + 2];
                            dst[di + 1] = src[si + 1];
                            dst[di + 2] = src[si];
                            dst[di + 3] = 255;
                        }
                    }
                    Ok(RawBgraImage { data: bgra, width, height, stride: dst_stride })
                }
                other => Err(format!("Unsupported raw pixel format: {other}")),
            }
        }
    }
}

fn ensure_engine(engine: &mut Option<OcrEngine>) -> Result<&mut OcrEngine, String> {
    if engine.is_none() {
        let models_dir = OcrEngine::default_models_dir();
        *engine = Some(OcrEngine::init(&models_dir, None)?);
    }
    Ok(engine.as_mut().unwrap())
}

fn recognize_file(engine: &mut Option<OcrEngine>, path: &str) -> Result<Vec<HelperWord>, String> {
    let img = decode_payload(InputPayload::FilePath(path.to_string()))?;
    let eng = ensure_engine(engine)?;
    let cancel = AtomicBool::new(false);
    let opts = OcrOptions {
        max_side: 2048,
        include_characters: true,
        ..Default::default()
    };
    let out = eng.recognize(&img, opts, None, None, &cancel)?;
    Ok(serialize_document(&out.document))
}

fn run_serve() -> i32 {
    let (tx, rx) = mpsc::channel::<ServeJob>();
    std::thread::spawn(move || {
        let stdin = io::stdin();
        let mut reader = BufReader::new(stdin.lock());
        let mut line = String::new();
        loop {
            line.clear();
            match reader.read_line(&mut line) {
                Ok(0) | Err(_) => break,
                Ok(_) => {
                    let trimmed = line.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    let job = if trimmed.starts_with('{') {
                        match serde_json::from_str::<JsonRequest>(trimmed) {
                            Ok(req) => {
                                let focus = req.focus.map(|[x, y]| PointI::new(x, y));
                                let payload = if let Some(n) = req.raw_bytes {
                                    let mut buf = vec![0u8; n];
                                    if reader.read_exact(&mut buf).is_err() {
                                        break;
                                    }
                                    let width = req.width.unwrap_or(0);
                                    let height = req.height.unwrap_or(0);
                                    let format = req.format.unwrap_or_else(|| "bgra".to_string());
                                    let bpp = if format.eq_ignore_ascii_case("rgb") { 3 } else { 4 };
                                    let stride = req.stride.unwrap_or(width as usize * bpp);
                                    InputPayload::RawFrame {
                                        bytes: buf,
                                        width,
                                        height,
                                        stride,
                                        format,
                                    }
                                } else if let Some(path) = req.path {
                                    InputPayload::FilePath(path)
                                } else {
                                    InputPayload::Invalid("Request missing path or rawBytes.".into())
                                };
                                ServeJob {
                                    payload,
                                    focus,
                                    stream: req.stream,
                                    include_characters: req.include_characters,
                                    max_side: req.max_side,
                                }
                            }
                            Err(e) => ServeJob {
                                payload: InputPayload::Invalid(format!("Invalid JSON request: {e}")),
                                focus: None,
                                stream: false,
                                include_characters: true,
                                max_side: 2048,
                            },
                        }
                    } else {
                        ServeJob {
                            payload: InputPayload::FilePath(trimmed.to_string()),
                            focus: None,
                            stream: false,
                            include_characters: true,
                            max_side: 2048,
                        }
                    };
                    if tx.send(job).is_err() {
                        break;
                    }
                }
            }
        }
    });

    let mut engine: Option<OcrEngine> = None;
    let stdout = io::stdout();
    let mut out = stdout.lock();

    loop {
        match rx.recv_timeout(Duration::from_secs(IDLE_SECONDS)) {
            Ok(job) => {
                let mut write_failed = false;
                let res = (|| -> Result<Vec<HelperWord>, String> {
                    let img = decode_payload(job.payload)?;
                    let eng = ensure_engine(&mut engine)?;
                    let cancel = AtomicBool::new(false);
                    let opts = OcrOptions {
                        max_side: job.max_side,
                        include_characters: job.include_characters,
                        ..Default::default()
                    };
                    let mut emit_partial = |doc: OcrDocument| {
                        if write_failed {
                            return;
                        }
                        let resp = ServeResponse {
                            partial: Some(true),
                            words: Some(serialize_document(&doc)),
                            error: None,
                        };
                        if let Ok(json) = serde_json::to_string(&resp) {
                            if writeln!(out, "{json}").is_err() || out.flush().is_err() {
                                write_failed = true;
                            }
                        }
                    };
                    let cb: Option<&mut dyn FnMut(OcrDocument)> = if job.stream {
                        Some(&mut emit_partial)
                    } else {
                        None
                    };
                    let outcome = eng.recognize(&img, opts, job.focus, cb, &cancel)?;
                    Ok(serialize_document(&outcome.document))
                })();

                if write_failed {
                    break;
                }
                let resp = match res {
                    Ok(words) => ServeResponse {
                        partial: if job.stream { Some(false) } else { None },
                        words: Some(words),
                        error: None,
                    },
                    Err(err) => ServeResponse {
                        partial: None,
                        words: None,
                        error: Some(err),
                    },
                };
                if let Ok(json) = serde_json::to_string(&resp) {
                    if writeln!(out, "{json}").is_err() || out.flush().is_err() {
                        break;
                    }
                }
            }
            Err(RecvTimeoutError::Timeout) | Err(RecvTimeoutError::Disconnected) => {
                // Exit cleanly after 60 s of inactivity (or parent EOF) so the OS reclaims 100% of model memory.
                break;
            }
        }
    }
    0
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() == 2 && args[1] == "--serve" {
        std::process::exit(run_serve());
    }
    if args.len() != 2 {
        eprintln!("usage: OcrHelper [--serve | <image-path>]");
        std::process::exit(2);
    }

    let mut engine: Option<OcrEngine> = None;
    match recognize_file(&mut engine, &args[1]) {
        Ok(words) => match serde_json::to_string(&words) {
            Ok(json) => {
                println!("{json}");
                std::process::exit(0);
            }
            Err(e) => {
                eprintln!("JSON error: {e}");
                std::process::exit(1);
            }
        },
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    }
}
