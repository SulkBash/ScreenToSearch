<img src="assets/ScreenToSearch.svg" alt="Screen to Search" width="52" height="52" />

# Screen to Search

[![Release](https://img.shields.io/github/v/release/SulkBash/ScreenToSearch?style=flat-square&color=4370C4&label=release)](https://github.com/SulkBash/ScreenToSearch/releases/latest)
[![Windows Build](https://img.shields.io/github/actions/workflow/status/SulkBash/ScreenToSearch/windows-build.yml?branch=main&style=flat-square&label=Windows)](https://github.com/SulkBash/ScreenToSearch/actions/workflows/windows-build.yml)

Hold a shortcut key to freeze your screen, then select text from anything visible, copy a cropped cutout, or read a QR code. Runs on Windows, macOS, and Linux with local OCR.

[![Watch Screen to Search copy text, capture a freehand cutout, and read a QR code on Windows.](docs/media/walkthrough-cover.webp)](https://cdn.jsdelivr.net/gh/SulkBash/ScreenToSearch@0d79afcdf122c68315cae1a164c5590beebc28e8/docs/media/screen-to-search-demo.mp4)

[Watch walkthrough (1080p, 60 fps)](https://cdn.jsdelivr.net/gh/SulkBash/ScreenToSearch@0d79afcdf122c68315cae1a164c5590beebc28e8/docs/media/screen-to-search-demo.mp4) · [Download MP4 (10 MB)](https://raw.githubusercontent.com/SulkBash/ScreenToSearch/0d79afcdf122c68315cae1a164c5590beebc28e8/docs/media/screen-to-search-demo.mp4) · [Media credits](docs/media/README.md)

## Download

Prebuilt archives and `SHA256SUMS.txt` are on the [Releases page](../../releases).

| Platform | Archive | Default hold shortcut |
| --- | --- | --- |
| Windows 10 / 11 (x64) | `ScreenToSearch-win-x64.zip` | <kbd>Caps Lock</kbd> |
| macOS 14+ (Apple Silicon) | `ScreenToSearch-macos-arm64.zip` | <kbd>Ctrl</kbd>+<kbd>Option</kbd>+<kbd>Space</kbd> |
| macOS 14+ (Intel) | `ScreenToSearch-macos-x64.zip` | <kbd>Ctrl</kbd>+<kbd>Option</kbd>+<kbd>Space</kbd> |
| Linux (Wayland & X11) | `ScreenToSearch-linux.zip` | <kbd>F8</kbd> |

## Usage

Hold your shortcut key (350 ms by default) or click **Capture** from the tray or menu bar icon to freeze all displays.

- **Smart (`A`)** (default): click a word, double-click a line or block, drag across text, click a highlighted QR code, or drag an empty area (extracts text if present, otherwise crops the image).
- **Text (`T`)**: select individual characters.
- **Rectangle (`R`)**: draw a rectangular crop box.
- **Lasso (`L`)**: draw a freehand cutout.

From a selection, you can **Copy text**, **Copy image**, **Search text** (Google, Bing, or DuckDuckGo), or **Translate** (12 target languages via Google Translate). For QR codes, you can preview the payload and choose **Open link** or **Copy contents**.

| Select text (`A` / `T`) | Freehand or box cutout (`L` / `R`) |
| --- | --- |
| ![Select the words Eagle Nebula in an image and choose Copy text.](docs/media/demo-smart-text.webp) | ![Press L, trace a pillar of gas and dust, and copy the cutout.](docs/media/demo-lasso-image.webp) |

| Read QR codes (`Q`) | Settings |
| --- | --- |
| ![Preview a QR code and copy its GitHub link.](docs/media/demo-qr-code.webp) | ![Settings window preview](docs/media/settings-preview.png) |

### Overlay shortcuts

| Key | Action |
| --- | --- |
| <kbd>A</kbd> / <kbd>T</kbd> / <kbd>R</kbd> / <kbd>L</kbd> | Switch between Smart, Text, Rectangle, and Lasso modes |
| <kbd>Q</kbd> | Select or cycle through detected QR codes in Smart mode |
| <kbd>←</kbd> <kbd>→</kbd> <kbd>↑</kbd> <kbd>↓</kbd> | Move between words (<kbd>←</kbd>/<kbd>→</kbd> step by character in Text mode) |
| <kbd>Shift</kbd> + Arrow keys | Extend or shrink a word or character selection |
| <kbd>Enter</kbd> | Select the focused word or character |
| <kbd>Ctrl</kbd>+<kbd>C</kbd> | Copy selected QR contents, text, or image |
| <kbd>Ctrl</kbd>+<kbd>Z</kbd> | Undo the last selection |
| <kbd>Delete</kbd> / <kbd>Backspace</kbd> | Clear the current selection |
| <kbd>Esc</kbd> | Close the overlay |

## Windows

1. Extract all files from `ScreenToSearch-win-x64.zip` into a permanent folder, keeping `onnxruntime.dll` and the `models` folder next to `ScreenToSearch.exe`.
2. Run `ScreenToSearch.exe`. It sits in the system tray:
   - Double-click the tray icon to open **Settings**.
   - Right-click the tray icon for **Capture**, **Settings**, or **Quit**.
   - Closing Settings hides the window without quitting the app.
3. In Settings, you can change the hold shortcut and hold duration (200–1000 ms), pick a search engine and translation language, toggle **GPU acceleration (DirectML)**, or enable **Launch at sign-in** (move the folder to its final location before enabling startup).

Settings are saved to `%LOCALAPPDATA%\CircleToSearch\settings.json`. To update, quit the running copy from the tray before replacing the files.

<details>
<summary>Build from source and self-tests (Windows)</summary>

Requires Windows 10 or 11 (x64) and the [Rust toolchain](https://rustup.rs/) (stable MSVC). See [rust/README.md](rust/README.md) for the workspace layout.

```powershell
cd rust
cargo build --release -p sts-win
```

Copy `onnxruntime.dll` (ONNX Runtime 1.20+) and `models/v6` next to `rust/target/release/ScreenToSearch.exe`, then launch it.

Built-in self-tests write JSON reports for local verification:

```powershell
.\ScreenToSearch.exe --stage2-selftest .\stage2-report.json
.\ScreenToSearch.exe --ocr-lifecycle-selftest .\ocr-lifecycle-report.json
.\ScreenToSearch.exe --ocr-image-report .\sample.png .\ocr-report.json
```

- `--stage2-selftest`: checks end-to-end OCR and selection output.
- `--ocr-lifecycle-selftest` (~1 minute): checks on-demand model loading, warm reuse, cancellation, 60-second idle unload, and post-reload recognition.
- `--ocr-image-report <image-path> <report-json-path>`: runs PP-OCRv6 detection and recognition on a single image.

</details>

## macOS

Requires macOS 14 or newer.

1. Unzip `ScreenToSearch-macos-arm64.zip` (Apple Silicon) or `ScreenToSearch-macos-x64.zip` (Intel) and move **Screen to Search.app** to `/Applications`.
2. Grant permissions when prompted:
   - **Screen & System Audio Recording** for screen capture (ScreenCaptureKit).
   - **Input Monitoring** for the global hold shortcut (defaults to <kbd>Ctrl</kbd>+<kbd>Option</kbd>+<kbd>Space</kbd>). Without it, **Capture now** still works from the menu bar.
3. Use the menu bar icon to pick the hold shortcut (<kbd>Ctrl</kbd>+<kbd>Option</kbd>+<kbd>Space</kbd>, <kbd>F8</kbd>, <kbd>F9</kbd>, <kbd>F10</kbd>, or <kbd>Caps Lock</kbd>), hold duration, search engine, translation language, **Start at login**, or **Hardware acceleration (CoreML)**.

<details>
<summary>Build from source (macOS)</summary>

Install Xcode Command Line Tools and the [Rust toolchain](https://rustup.rs/), then run from the repository root:

```sh
sh macos/build-app.sh
open 'macos/dist/Screen to Search.app'
```

This builds the Swift app and Rust `OcrHelper` binary (`sts-ocr-helper`) and bundles `libonnxruntime.dylib` and `models/v6` inside the `.app`.

</details>

## Linux

The Linux app ([linux/screen_to_search.py](linux/screen_to_search.py)) uses GTK 3 on Wayland and X11. Release archives bundle the Rust `OcrHelper` binary, `libonnxruntime.so`, and PP-OCRv6 models.

1. Extract `ScreenToSearch-linux.zip` (or clone this repo), keeping `linux/models/v6` and `linux/OcrHelper` beside the scripts.
2. Install system dependencies. On Debian/Ubuntu: `python3-gi`, `python3-cairo`, `python3-gi-cairo`, `gir1.2-gtk-3.0`, `gir1.2-ayatanaappindicator3-0.1`, plus `wl-clipboard` on Wayland or `xclip` and `python3-xlib` on X11.
3. Optionally install QR support (and Python OCR if running from a source checkout without `OcrHelper`):

```sh
python3 -m pip install "zxing-cpp>=3.0.0"
# Only needed from a source checkout without the bundled OcrHelper:
# python3 -m pip install "rapidocr>=3.10.0" onnxruntime
```

4. Check the environment and register the desktop entry:

```sh
python3 linux/screen_to_search.py --check
python3 linux/screen_to_search.py --install-desktop
```

5. Launch **Screen to Search** from your application menu. The install step copies the scripts and models to your local data directory so XDG portals can identify the app.

### Desktop and portal support

| Session | Fullscreen capture | Hold shortcut |
| --- | --- | --- |
| GNOME 48+ / KDE Wayland | [Screenshot portal](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.Screenshot.html) | [Global Shortcuts portal](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.GlobalShortcuts.html) (`F8` suggested) |
| Other Wayland (both portals) | Screenshot portal | Global Shortcuts portal |
| Wayland without shortcut portal (e.g. Sway) | Screenshot portal, `grim`, or `spectacle` | Compositor keybindings (see below) |
| X11 | `maim`, ImageMagick `import`, `gnome-screenshot`, or `spectacle` | X11 key grab via `python3-xlib` (`F8`, `F9`, or `F10`) |

<details>
<summary>GNOME tray icon, Sway bindings, and Linux notes</summary>

- **GNOME top-bar icon:** Install [AppIndicator and KStatusNotifierItem Support](https://extensions.gnome.org/extension/615/appindicator-support/). Without a tray, launching the app again reopens Settings.
- **Shortcut behavior:** On Wayland, your desktop controls which global shortcuts are allowed. On X11, unbind `F8`, `F9`, or `F10` from any existing desktop shortcut before selecting it in Settings. Quick taps on the bound key are consumed rather than passed to the focused window.
- **Sway and compositors without a Global Shortcuts portal:** Start the app from its launcher and bind press and release events in your compositor config. In [Sway](https://github.com/swaywm/sway/blob/master/sway/sway.5.scd) (`~/.config/sway/config`):

```text
bindsym --no-repeat F8 exec $HOME/.local/share/screen-to-search/launch --shortcut-pressed
bindsym --release F8 exec $HOME/.local/share/screen-to-search/launch --shortcut-released
```

  If your compositor only supports a single press binding, use `launch --capture` to capture immediately without hold detection.
- **Config and fallback:** Settings are stored in `$XDG_CONFIG_HOME/screen-to-search/settings.json` (or `~/.config/screen-to-search/settings.json`). If GTK is unavailable, the app falls back to a minimal Tkinter region-capture window.

</details>

## Privacy and notes

- Screen capture, PP-OCRv6 text recognition, and QR decoding run locally. No screenshots or telemetry are sent anywhere.
- **Search text**, **Translate**, and QR **Open link** open your default browser only when you click them.
- OCR runs in a separate worker process that loads models on demand and exits after 60 seconds of inactivity to release memory (~1.6 MB resident while idle on Windows). On 4K and ultrawide screens, overlapping tiles preserve small text and QR codes; Windows HDR displays are tone-mapped via DXGI.
- Very small, heavily stylized, or low-contrast text can be missed by OCR. On Windows, DRM-protected video and windows with display affinity protection appear blank in captures.

## License

- Application code: [MIT License](LICENSE)
- Bundled PaddleOCR v6 models and RapidOcrNet-derived components: [Apache 2.0](APACHE-2.0-LICENSE.txt)
- Third-party attributions: [THIRD_PARTY_LICENSES.txt](THIRD_PARTY_LICENSES.txt)

Screen to Search is an independent open-source project and is not affiliated with Google or Samsung.
