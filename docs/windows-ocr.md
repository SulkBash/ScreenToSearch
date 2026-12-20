# Windows CPU OCR in 1.1

The Windows worker detects once per frame. Recognition starts with crops near the pointer. A later OCR result keeps the user's selection stable. Small desktop labels can use evidence already present in the probability map. The grouping rule checks whether a single digit is centered under a short caption and whether the neighboring gaps separate it from other labels.

## Choosing a detector

The specialized path runs on Windows x64 only. It requires AVX2 and FMA, excludes AVX-512F because the blocked channel layout can differ, and checks the SHA-256 fingerprints of the detector and ONNX Runtime DLL. It uses the original recognizer. Hardware execution providers and unsupported configurations retain the standard detector. Set `SCREEN_TO_SEARCH_STOCK_OCR=1` to force the standard CPU implementation when hardware acceleration is off.

Each of four entrance convolutions checks a complete input neighborhood against its left neighbor before copying four outputs. Otherwise it computes the normal result with the same FP32 accumulation order. The two 48-channel blocks compress adjacent identical feature vectors. The block with a 3×3 convolution checks entire columns including halo rows and keeps the two edges and a representative interior column. The detector also avoids redundant layout conversions and combines two upsampling operations. All reuse is local to a scan. There is no cross-frame cache.

## Evidence and limits

The release library and standard detector produced identical recognized documents, including word and character geometry, on 755 local inputs. Centering altered grouping on 87 of 436 desktop label cases. Exact target groups increased from 142 to 217 and exact neighboring labels from 437 to 513, with no previously correct target or neighbor lost on this set. The remaining 319 inputs kept the same groups. These checks compare the candidate with the single-pass development baseline. The layouts include correlated variations and the results do not describe every desktop.

On a Ryzen 5 5600 with ONNX Runtime 1.29.0, a 64-image comparison with two measured scans per image per mode gave the following means. All modes in this table already include the optimized entrance, upsampling and 48-channel pointwise path. The panel includes 16 paired flat and grainy layouts plus 32 other inputs. Times exclude startup, capture, image decoding and rendering. Private memory is the median sampled after scans.

| Additional change | Detection ms | OCR and grouping ms | Private MiB |
| --- | ---: | ---: | ---: |
| None | 142.44 | 245.62 | 234 |
| Independent entrance checks | 140.66 | 241.78 | 236.5 |
| Propagated masks and adaptive sampling | 142.17 | 244.25 | 236.5 |
| Independent checks and additional 96-channel reuse | 142.35 | 245.00 | 277.5 |
| Same deeper split with 96-channel reuse off | 143.52 | 246.20 | 279 |

The independent check saved 3.85 ms on average compared with the first row. The paired 95% bootstrap interval was 0.60 to 7.44 ms. The difference between independent and adaptive checks was inconclusive. The simpler code avoided maintaining masks and a separate dispatch policy. The deeper split cost more time and memory even after skipping repeated features, so it stays out of the application. The same is true of the fixed image-size selector. The prototype classifier shortcut and border removal remain experimental.

## Model assets

The original models remain alongside the portable binary. The specialized graph and packed weights under `rust/crates/sts-core/src/ocr/cpu/data` derive from the same Apache-2.0 PP-OCRv6 detector. Rust embeds these files at compile time. They require no Python installation at runtime.

For a model audit, use the original bundled detector and the 8-channel CPU-optimized graph generated with ONNX Runtime 1.29.0 at graph optimization level ALL. Run `python tools/prepare_cpu_detector.py optimized.onnx fresh-directory` with NumPy installed. The exporter checks the source graph fingerprints. Compare all ten output files to the embedded assets before updating the runtime or the model. A different CPU, optimizer or graph order requires revalidation of the channel packing, graph partitions and tensor names.
