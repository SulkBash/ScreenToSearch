use std::fs;
use std::io::{self, BufRead, Write};
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::Duration;

use serde::Serialize;
use sts_core::models::{OcrDocument, RawBgraImage};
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
    words: Option<Vec<HelperWord>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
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

fn recognize_file(engine: &mut Option<OcrEngine>, path: &str) -> Result<Vec<HelperWord>, String> {
    let bytes = fs::read(path).map_err(|e| format!("Failed to read {path}: {e}"))?;
    let img = RawBgraImage::from_encoded(&bytes)?;
    if engine.is_none() {
        let models_dir = OcrEngine::default_models_dir();
        *engine = Some(OcrEngine::init(&models_dir, None)?);
    }
    let cancel = AtomicBool::new(false);
    let opts = OcrOptions {
        max_side: 2048,
        include_characters: true,
        ..Default::default()
    };
    let out = engine
        .as_mut()
        .unwrap()
        .recognize(&img, opts, None, None, &cancel)?;
    Ok(serialize_document(&out.document))
}

fn run_serve() -> i32 {
    let (tx, rx) = mpsc::channel::<String>();
    std::thread::spawn(move || {
        let stdin = io::stdin();
        for line in stdin.lock().lines() {
            match line {
                Ok(text) => {
                    let trimmed = text.trim().to_string();
                    if !trimmed.is_empty() && tx.send(trimmed).is_err() {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
    });

    let mut engine: Option<OcrEngine> = None;
    let stdout = io::stdout();
    let mut out = stdout.lock();

    loop {
        match rx.recv_timeout(Duration::from_secs(IDLE_SECONDS)) {
            Ok(image_path) => {
                let resp = match recognize_file(&mut engine, &image_path) {
                    Ok(words) => ServeResponse {
                        words: Some(words),
                        error: None,
                    },
                    Err(err) => ServeResponse {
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
