# ScreenToSearch — Native Rust Rewrite (Windows)

Full native Rust implementation of ScreenToSearch for Windows (`x86_64-pc-windows-msvc`), zero .NET/WinForms runtime dependency.

## Workspace Layout

- `crates/sts-core`: Platform-independent OCR, text layout, selection geometry, QR decoding, and settings.
  - `ocr/`: PP-OCRv6 Small detector + LPT parallel multi-core recognizer pool over `ort` (`load-dynamic`), SIMD bilinear resize (`fast_image_resize`), Suzuki-Abe contour extraction, rotating calipers, and `CalRecBoxes` word/character box mapping.
  - `qr.rs`: Native + inverted + 2× upscaled multi-QR detection via `rxing`.
  - `layout.rs` / `selection.rs` / `text.rs`: Multilingual CJK+Latin text grouping, spatial hit indexing, smart tap/word/character slicing.
  - `settings.rs`: Compatible with `%LOCALAPPDATA%\CircleToSearch\settings.json`.
- `crates/sts-win`: Native Win32 Windows binary (`ScreenToSearch.exe`).
  - `tray.rs`: Single-instance mutex + named pipe, system tray host, hold-duration timer.
  - `hooks.rs`: `WH_KEYBOARD_LL` + `RIDEV_INPUTSINK` Raw Input hold shortcut with short-tap replay.
  - `capture.rs`: Parallel multi-monitor Win32 `BitBlt` + `CreateDIBSection` capture.
  - `worker.rs`: Out-of-process `--ocr-worker` over Win32 Named Pipe + `CreateFileMappingW` shared memory + 60 s idle auto-exit.
  - `overlay.rs`: Fullscreen multi-monitor Win32 overlay (Smart (Ctrl+drag for an exact rectangle), Lasso, and Color modes, [single-pass Windows OCR](../docs/windows-ocr.md), QR panel, undo, keyboard nav, clipboard text & `CF_DIB` copy).
  - `settings_ui.rs`: Frameless dark native Win32 Settings window with DWM rounded corners, shortcut recorder, hold slider, startup toggle, and dropdowns.
  - `selftest.rs`: `--ocr-image-report`, `--stage2-selftest`, and `--ocr-lifecycle-selftest`.

## Build & Run

```powershell
cd rust
cargo build --release --workspace
```

Place `onnxruntime.dll` (ONNX Runtime v1.20+) and `models/v6/` beside `target/release/ScreenToSearch.exe`, then launch `ScreenToSearch.exe`.

## Self-Tests

See [OCR benchmarks](../benchmarks/ocr/README.md) for the Windows desktop fixtures, scoring scripts and timing reports.

```powershell
.\ScreenToSearch.exe --ocr-image-report ..\docs\media\wikipedia-reference.png wiki-report.json
.\ScreenToSearch.exe --stage2-selftest stage2-report.json
.\ScreenToSearch.exe --ocr-lifecycle-selftest lifecycle-report.json
```
