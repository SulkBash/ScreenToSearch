#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod capture;
mod d2d;
mod history;
mod hooks;
mod overlay;
mod pin;
mod selftest;
mod settings_ui;
mod tray;
mod updater;
mod win_util;
mod worker;

use windows::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};

fn main() {
    let args: Vec<String> = std::env::args().collect();

    // Fast path: out-of-process OCR worker — skip all UI / DPI / tray init.
    if args.len() >= 5 && args[1].eq_ignore_ascii_case("--ocr-worker") {
        let parent_pid: u32 = args[4].parse().unwrap_or(0);
        let code = worker::run_worker_process(&args[2], &args[3], parent_pid);
        std::process::exit(code);
    }

    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }

    if args.len() >= 4 && args[1].eq_ignore_ascii_case("--ocr-image-report") {
        let code = selftest::run_ocr_image_report(&args[2], &args[3]);
        std::process::exit(code);
    }

    if args.len() >= 3 && args[1].eq_ignore_ascii_case("--stage2-selftest") {
        let code = selftest::run_stage2_selftest(&args[2]);
        std::process::exit(code);
    }

    if args.len() >= 3 && args[1].eq_ignore_ascii_case("--ocr-lifecycle-selftest") {
        let code = selftest::run_ocr_lifecycle_selftest(&args[2]);
        std::process::exit(code);
    }

    let code = tray::run();
    std::process::exit(code);
}
