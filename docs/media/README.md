# README media credits & regeneration

## Image credits

The walkthrough and the text and lasso demos use a resized [Pillars of Creation composite from the James Webb Space Telescope](https://science.nasa.gov/asset/webb/pillars-of-creation-nircam-and-miri-composite-image/) (NASA, ESA, CSA, STScI). Joseph DePasquale, Alyssa Pagan, and Anton Koekemoer at STScI processed the image. The renderer crops the local copy, `webb-pillars.webp`, for each scene.

The [22-second film](https://cdn.jsdelivr.net/gh/SulkBash/ScreenToSearch@0d79afcdf122c68315cae1a164c5590beebc28e8/docs/media/screen-to-search-demo.mp4) and three silent feature clips use native Windows frames. The [capture harness](../../tools/native_demo.rs) feeds sample images to the app's OCR engine and QR decoder, calls its selection methods, and captures the Win32 overlay directly from [SurfaceState::paint](../../rust/crates/sts-win/src/overlay.rs). It scripts the gestures and copy feedback offscreen without accessing the desktop or clipboard. The editor adds the cursor, camera moves, titles, and an original synthesized score. The separate static settings preview remains an illustration.

### OCR test fixture

`wikipedia-reference.png` is a cropped screenshot of [“Pillars of Creation”](https://en.wikipedia.org/w/index.php?title=Pillars_of_Creation&oldid=1381725509) by Wikipedia contributors. Wikipedia's article text is available under [CC BY-SA 4.0](https://creativecommons.org/licenses/by-sa/4.0/). The cropped screenshot is distributed under the same license.

The 1995 Hubble photograph shown in the article is credited to [NASA/ESA, Jeff Hester and Paul Scowen (Arizona State University)](https://esahubble.org/images/opo9544a/).

## Regenerating the demos on Windows

Use the [Windows Rust build prerequisites](../../rust/README.md), with the OCR models in `models/v6` and `onnxruntime.dll` in `rust/target/release`. The [editor](../../tools/generate_readme_demo.py) uses Segoe UI, Georgia, and FFmpeg with `libx264`, `aac`, and `libwebp_anim`. Run from the repository root.

```powershell
python -m pip install Pillow numpy scipy opencv-python
python tools/generate_readme_demo.py
```

The default run captures frames into `%TEMP%/sts-native-film` and encodes a 1920 × 1080 MP4 at 60 fps and three 960 × 540 animated WebP clips at 24 fps. It also writes the cover and settings preview.

- `--only preview` writes a contact sheet named `preview.png` in the temporary folder.
- `--only video`, `--only cover`, `--only smart`, `--only lasso`, `--only qr`, or `--only settings` renders one asset.
- `--reuse` skips native capture when editing existing frames. Omit it after changing the sample images or app code.

The playback and download links use the commit that contains the MP4. After replacing the film, update the commit in both READMEs so the cover opens the new version.
