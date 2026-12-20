# Earlier OCR experiments on desktop screenshots

These notes describe earlier experiments. See [Windows CPU OCR in 1.1](../../docs/windows-ocr.md) for the shipped behavior and [OCR benchmarks](README.md) for the padding comparison.

## Windows single-pass candidate

The Windows worker calls `recognize_single_pass` for one detector run per frame. It prioritizes recognition near the pointer and skips the separate preview and overlapping tiles. Small text on large screens can suffer when the whole frame is reduced. The worker keeps the CPU memory reuse described below.

When block alignment would strongly shrink a small landscape image in both directions, the candidate pads to a multiple of 32. Portrait images keep their previous sampling grid. A compact detector response below a label can supply a digit crop, with at most four supplemental crops per screen. The recognizer must return one ASCII digit with at least 0.99 confidence. This adds bounded recognition work without running the detector again.

## Earlier cursor preview experiment

The following measurements describe the optional preview path in the core library. They do not measure the single-pass Windows worker.

The overlay can now show text near the pointer while the full CPU scan runs. On a qualifying screen the engine first detects text in a 640 × 160 native-resolution crop, recognizes nearby boxes and maps words and characters back to screen coordinates. It skips boxes within four pixels of an artificial crop edge. This reduces the chance of showing truncated words, but a preview can still omit part of a line or differ from the final result.

The preview requires a focus point, a streaming callback, a CPU detector, a frame of at least 900,000 pixels that fits the crop and a scan limit of at least 1280. Tiled scans keep their existing larger preview. The engine always builds the final document from the normal scan unless canceled. Capturing the screen, starting the worker, transferring results and drawing the overlay are outside the timings below.

Full scans borrow unchanged frames and packed resize inputs. Windows x64 CPU sessions also reuse temporary buffers across layers through [ONNX Runtime's memory arena](https://onnxruntime.ai/docs/get-started/with-c.html#share-allocators-between-sessions), requesting release of unused regions after each inference. The runtime can retain some memory. Hardware detectors keep their old allocator settings.

## Windows x64 CPU results

The table gives median milliseconds on this machine with ONNX Runtime 1.29 and the bundled PP-OCRv6 Small models. Target time ends at the first callback or final result containing the exact labeled region under the pointer, ignoring whitespace. Full time includes preview work. Lower is better.

| Input | Target before | Target after | Full before | Full after |
| --- | ---: | ---: | ---: | ---: |
| Desktop 1280 × 720 | 583 | 58 | 713 | 543 |
| Desktop 1366 × 768 | 647 | 54 | 771 | 608 |
| Desktop 1920 × 1080 | 1140 | 60 | 1242 | 1131 |
| Desktop 2048 × 1152 | 1364 | 61 | 1467 | 1291 |
| Settings | 295 | 205 | 416 | 290 |
| Slime Rancher | 158 | 99 | 158 | 99 |
| Wikipedia | 1042 | 731 | 1909 | 1360 |
| YouTube | 660 | 70 | 951 | 689 |
| **All trials** | **664** | **72** | **848** | **672** |

Two runs per version in opposite order, with one warmup and five timed targets per image in each run. Both versions matched the same 76 of 80 timed targets at some point and 74 on the first result. Target medians exclude misses. Full medians include all 80 trials. Final serialized documents matched byte for byte across all eight inputs, including word and character positions. One title preview omitted the start of the line. The baseline also missed that title's punctuation. Neither version recovered a small isolated digit on another screenshot.

The preview applied to the four synthetic desktops and YouTube. Across the four real screenshots alone, median target time fell from 450 to 172 ms. The small sample, repeated labels and variable machine load limit generalization. A separate run with memory changes alone measured 442 ms to target and 594 ms to completion. The extra preview pass trades some full-scan speed for earlier selection. Peak process working set rose from 527–529 MiB to 577–581 MiB with the combined changes.

These measurements cover warm CPU inference. GPU, cold launch and end-to-end UI latency remain unmeasured. A separate functional check canceled a scan at its first preview and reused the engine successfully. Another confirmed identical streaming and non-streaming final documents on a 3840 × 2160 frame built by repeating the 1080p fixture.

## Detector accuracy

The four generated desktop layouts contain 104 labeled regions. Four screenshots add 71. A word belongs to the region containing its center. Scoring ignores whitespace, preserves case and punctuation, and excludes unlabeled areas. Character error rate is total edit distance divided by the reference character count.

| Detector settings | Exact regions | Character error rate |
| --- | ---: | ---: |
| Current | 166/175 | 0.541% |
| PaddleOCR normalization | 167/175 | 0.541% |
| Lower thresholds | 164/175 | 0.625% |
| Both changes | 165/175 | 0.625% |

The [upstream evaluation configuration](https://github.com/PaddlePaddle/PaddleOCR/blob/main/configs/det/PP-OCRv6/PP-OCRv6_small_det.yml) uses channel-specific means and standard deviations, a pixel threshold of 0.20 and a box threshold of 0.45. These trials varied just those settings. Recognition stayed fixed. The normalization change recovered a missing 2 but lost AI from AI Tools and changed a correct 6 to 9 elsewhere. Keep the existing defaults until a broader test shows a consistent benefit.

## Reproduction

Run from the repository root with the bundled models and Windows runtime in `rust/target/release/onnxruntime.dll`. Use `benchmarks/ocr/ocr_rounding_fixture.ps1` to generate the four desktop inputs. Extra local screenshots require matching PNG and UTF-8 TSV files in `rust/target/rounding-bench/inputs`. Each TSV row contains x, y, width, height and expected text, separated by tabs.

```powershell
cargo test --manifest-path rust/Cargo.toml --release -p sts-core cursor_latency -- --ignored --nocapture
cargo test --manifest-path rust/Cargo.toml --release -p sts-core detector_settings -- --ignored --nocapture
```

The latency test prints one JSON record per timed scan and checks that every focus position produces the same final document. It writes final documents to `rust/target/cursor-bench`. Set `STS_BENCH_SINGLE_PASS=1` for a comparison without the cursor preview on these non-tiled inputs. The detector experiment writes four documents per input to `rust/target/detector-bench`.
