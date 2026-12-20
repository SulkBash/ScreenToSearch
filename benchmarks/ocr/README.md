# Windows OCR benchmarks

The rounding benchmark compares three detector input sizes using one detector call per scan. It runs two warmups and 20 measured scans per input and variant. The Rust tests live in [sts-core](../../rust/crates/sts-core/src/ocr/rounding_bench.rs) so they can call the internal OCR routines.

Run these commands in PowerShell from the repository root with Python 3, Cargo, the models in `models/v6/` and ONNX Runtime in `rust/target/release/onnxruntime.dll`.

```powershell
./benchmarks/ocr/ocr_rounding_fixture.ps1
cargo test --manifest-path rust/Cargo.toml --release -p sts-core benchmark_rounding -- --ignored --nocapture
python benchmarks/ocr/ocr_rounding_score.py
python benchmarks/ocr/ocr_padding_report.py
```

The fixture script generates four desktops with 104 labeled regions in `rust/target/rounding-bench/inputs/`. To include local screenshots, add matching `.png` and UTF-8 `.tsv` files there before running Cargo. Use images up to 2400 × 2000 pixels. Each row gives the left edge, top edge, width, height and expected text separated by tabs. Use one non-overlapping region per line and omit the header.

Open `rust/target/rounding-bench/padding/comparison.md` for the results. Rerunning the benchmark replaces the local timings and reports. Keep screenshots and generated outputs under `rust/target/` so they stay out of Git.

See [earlier OCR experiments](ocr-performance.md) for the cursor latency and detector settings tests and [Windows CPU OCR](../../docs/windows-ocr.md) for the shipping implementation.
