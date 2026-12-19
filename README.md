<div align="center">

<img src="assets/ScreenToSearch.svg" alt="Screen to Search logo" width="88" height="88" />

# Screen to Search

**Circle, highlight, or click anything on your screen — copy unselectable text, capture cutouts, decode QR codes, search, or translate. 100% local OCR.**

[![Release](https://img.shields.io/github/v/release/SulkBash/ScreenToSearch?style=flat-square&color=4370C4&label=release)](https://github.com/SulkBash/ScreenToSearch/releases/latest)
[![Platforms](https://img.shields.io/badge/platforms-Windows%20%7C%20macOS%20%7C%20Linux-2b3b55?style=flat-square)](#download--platform-support)
[![OCR](https://img.shields.io/badge/OCR-Local%20PP--OCRv6-2a7b88?style=flat-square)](#performance--architecture)
[![Windows Build](https://img.shields.io/github/actions/workflow/status/SulkBash/ScreenToSearch/windows-build.yml?branch=main&style=flat-square&label=Windows)](https://github.com/SulkBash/ScreenToSearch/actions/workflows/windows-build.yml)
[![License](https://img.shields.io/badge/license-MIT%20%2F%20Apache--2.0-4c6280?style=flat-square)](#license)

[Features](#feature-demos) · [Download](#download--platform-support) · [How to Use](#how-to-use) · [Platform Guides](#windows) · [Architecture](#performance--architecture) · [Privacy](#privacy-and-limitations)

<br />

<a href="https://cdn.jsdelivr.net/gh/SulkBash/ScreenToSearch@0d79afcdf122c68315cae1a164c5590beebc28e8/docs/media/screen-to-search-demo.mp4"><img src="docs/media/walkthrough-cover.webp" alt="Watch Screen to Search copy text, capture a freehand cutout, and read a QR code on Windows." width="860" /></a>

<sub><a href="https://cdn.jsdelivr.net/gh/SulkBash/ScreenToSearch@0d79afcdf122c68315cae1a164c5590beebc28e8/docs/media/screen-to-search-demo.mp4">Watch the Windows demo (1080p, 60 fps)</a> · <a href="https://raw.githubusercontent.com/SulkBash/ScreenToSearch/0d79afcdf122c68315cae1a164c5590beebc28e8/docs/media/screen-to-search-demo.mp4">Download MP4 (10 MB)</a> · <a href="#feature-demos">View silent clips</a> · <a href="docs/media/README.md">Credits and production notes</a></sub>

</div>

---

## Why Screen to Search?

Want to copy text from a screenshot, grab a line from a paused video, look up an error dialog, or scan a QR code on your monitor? **Screen to Search** freezes your display on a brief key hold and turns everything visible into selectable words, characters, cutouts, and clickable QR links — without uploading a single pixel.

- **Select text anywhere** — Click or drag across text inside images, videos, PDFs, games, or locked UI labels. Switch between whole-word **Smart** mode and character-precise **Text** mode.
- **Circle / Lasso & Rectangle capture** — Draw a box or freehand lasso around anything on screen. Smart area drags automatically extract text when present, or copy the cropped image when not.
- **Built-in local QR code scanner** — Smart mode highlights QR codes on screen automatically. Click one (or press <kbd>Q</kbd>) to preview its contents, open links, or copy decoded text locally.
- **Instant actions** — **Copy text**, **Copy image**, **Search text** (Google, Bing, or DuckDuckGo), or **Translate** (12 target languages via Google Translate).
- **Ultra-lightweight footprint** — Pure native Rust Win32 tray app on Windows (**~1.6 MB idle RAM**, **2.64 MB binary**), native Swift + Rust on macOS (**~35 MB**), and GTK 3 on Linux. OCR models load on demand and automatically unload after 60 seconds of inactivity.
- **100% local & private** — Screen capture, PP-OCRv6 text recognition, and QR decoding all run strictly on your device.

---

## Feature Demos

<table>
  <tr>
    <td width="50%" valign="top">
      <h3 align="center">Select text in an image</h3>
      <p align="center">
        <img src="docs/media/demo-smart-text.webp" alt="Select the words Eagle Nebula in an image and choose Copy text." width="100%" />
      </p>
      <p>
        Click a word or drag across a passage in <strong>Smart (<kbd>A</kbd>)</strong> mode, or switch to <strong>Text (<kbd>T</kbd>)</strong> mode to select exact characters, numbers, or substrings — then copy, search, or translate in one click.
      </p>
    </td>
    <td width="50%" valign="top">
      <h3 align="center">Capture a freehand cutout</h3>
      <p align="center">
        <img src="docs/media/demo-lasso-image.webp" alt="Press L, trace a pillar of gas and dust, and copy the cutout." width="100%" />
      </p>
      <p>
        Press <kbd>L</kbd> to circle any object with a freehand lasso or <kbd>R</kbd> to draw a rectangle. Copy the bright cutout straight to your clipboard, or drag an empty area in Smart mode to auto-detect text vs. image.
      </p>
    </td>
  </tr>
  <tr>
    <td width="50%" valign="top">
      <h3 align="center">Read a QR code</h3>
      <p align="center">
        <img src="docs/media/demo-qr-code.webp" alt="Preview a QR code and copy its GitHub link." width="100%" />
      </p>
      <p>
        In <strong>Smart</strong> mode, QR codes on screen are automatically highlighted. Click a code or press <kbd>Q</kbd> to cycle through detected codes, inspect the decoded payload, and choose <strong>Open link</strong> or <strong>Copy contents</strong>.
      </p>
    </td>
    <td width="50%" valign="top">
      <h3 align="center">Customize your shortcuts</h3>
      <p align="center">
        <img src="docs/media/settings-preview.png" alt="Native dark Win32 Settings window preview" width="100%" />
      </p>
      <p>
        Customize your hold shortcut and hold duration (200–1000 ms), toggle <strong>Launch at sign-in</strong> or <strong>GPU acceleration (DirectML)</strong>, pick your preferred search engine (Google, Bing, DuckDuckGo), and choose your translation target language.
      </p>
    </td>
  </tr>
</table>

---

## Download & Platform Support

Grab the latest prebuilt archive from the [**Releases page**](../../releases) (checksums are provided in `SHA256SUMS.txt`):

| Platform | Release Archive | Default Hold Shortcut | Native Stack | QR Engine | Idle OCR RAM |
| --- | --- | --- | --- | --- | --- |
| **Windows 10 / 11 (x64)** | `ScreenToSearch-win-x64.zip` | Hold <kbd>Caps Lock</kbd> | Rust Win32 + `sts-core` (ONNX Runtime) | Local (`rxing` / `sts-core`) | ~1.6 MB resident; OCR worker exits after 60 s |
| **macOS 14+ (Apple Silicon)** | `ScreenToSearch-macos-arm64.zip` | Hold <kbd>Ctrl</kbd>+<kbd>Option</kbd>+<kbd>Space</kbd> | Swift menu bar + Rust `OcrHelper` | Apple Vision | 0 MB OCR in host; helper exits after 60 s |
| **macOS 14+ (Intel)** | `ScreenToSearch-macos-x64.zip` | Hold <kbd>Ctrl</kbd>+<kbd>Option</kbd>+<kbd>Space</kbd> | Swift menu bar + Rust `OcrHelper` | Apple Vision | 0 MB OCR in host; helper exits after 60 s |
| **Linux (Wayland & X11)** | `ScreenToSearch-linux.zip` | Hold <kbd>F8</kbd> (configurable) | GTK 3 + Rust `OcrHelper` (RapidOCR fallback) | `zxing-cpp` | Helper exits after 60 s |

---

## How to Use

1. **Trigger a capture** — Hold your configured shortcut briefly (**350 ms** by default) to freeze every display with a darkened selection overlay, or choose **Capture** from the tray / menu bar icon.
2. **Select anything on screen** —
   - **Smart (`A`)** *(default)*: Click a word, double-click to select a full line/block, drag across a passage, click a highlighted QR code, or drag from an empty area (auto-selects text if found, otherwise the image region).
   - **Text (`T`)**: Click or drag across individual recognized characters for exact selections.
   - **Rectangle (`R`)**: Draw a rectangular crop box.
   - **Lasso (`L`)**: Draw a freehand contour around any subject.
3. **Act on your selection** — Choose **Copy text**, **Copy image**, **Search text**, or **Translate** (or **Open link** / **Copy contents** for QR codes).

### Keyboard Shortcuts (Capture Overlay)

| Key | Action |
| --- | --- |
| <kbd>A</kbd> / <kbd>T</kbd> / <kbd>R</kbd> / <kbd>L</kbd> | Switch between **Smart**, **Text**, **Rectangle**, and **Lasso** modes |
| <kbd>Q</kbd> | Select / cycle through detected QR codes in Smart mode |
| <kbd>←</kbd> <kbd>→</kbd> <kbd>↑</kbd> <kbd>↓</kbd> | Move between recognized words (<kbd>←</kbd>/<kbd>→</kbd> step by character in Text mode) |
| <kbd>Shift</kbd> + Arrow keys | Extend or contract a word or character selection |
| <kbd>Enter</kbd> | Select the focused word or character |
| <kbd>Ctrl</kbd>+<kbd>C</kbd> | Copy selected QR contents, text, or image |
| <kbd>Ctrl</kbd>+<kbd>Z</kbd> | Undo the last selection |
| <kbd>Delete</kbd> / <kbd>Backspace</kbd> | Clear the current selection |
| <kbd>Esc</kbd> | Close the capture overlay |

---

## Windows

### Get started

1. Download `ScreenToSearch-win-x64.zip` from the [Releases page](../../releases) and extract the **entire archive** into a permanent folder.
2. Keep `onnxruntime.dll` and the `models` folder next to `ScreenToSearch.exe`, then launch `ScreenToSearch.exe`. It is a standalone native Rust Win32 executable with no .NET or Python runtime required.
3. Screen to Search lives quietly in the **system tray**:
   - **Double-click** the tray icon to open **Settings**.
   - **Right-click** the tray icon to **Capture**, open **Settings**, or **Quit**.
   - Closing Settings hides the window without quitting the app.
   - Enable **Launch at sign-in** in Settings to start automatically in the tray whenever you sign in to Windows (keep the extracted app in a permanent folder before enabling it).

Settings are stored at `%LOCALAPPDATA%\CircleToSearch\settings.json`.

> **Updating on Windows:** Quit the running copy from the system tray before extracting and launching the new version.

<details>
<summary><strong>Build from source &amp; contributor self-tests (Windows)</strong></summary>

<br />

You need Windows 10 or 11 (x64) and the [Rust toolchain](https://rustup.rs/) (stable MSVC). From the repository root:

```powershell
cd rust
cargo build --release -p sts-win
```

Copy `onnxruntime.dll` (ONNX Runtime 1.20+) and `models/v6` beside `rust/target/release/ScreenToSearch.exe`, then run `ScreenToSearch.exe`.

#### Local self-tests for contributors

The Windows binary ships with built-in verification commands that emit inspectable JSON reports:

```powershell
.\ScreenToSearch.exe --stage2-selftest .\stage2-report.json
.\ScreenToSearch.exe --ocr-lifecycle-selftest .\ocr-lifecycle-report.json
.\ScreenToSearch.exe --ocr-image-report .\sample.png .\ocr-report.json
```

- `--stage2-selftest` verifies end-to-end OCR and selection correctness.
- `--ocr-lifecycle-selftest` (~1 minute) verifies on-demand loading, warm reuse, cancellation, automatic 60-second idle unload, and post-reload recognition with timing and private memory metrics.
- `--ocr-image-report <image-path> <report-json-path>` runs the bundled PP-OCRv6 detector and recognizer on a single image for debugging.

</details>

---

## macOS

### Get started

1. Download `ScreenToSearch-macos-arm64.zip` (Apple Silicon) or `ScreenToSearch-macos-x64.zip` (Intel) from the [Releases page](../../releases), unzip, and move **Screen to Search.app** to `/Applications`. Requires **macOS 14 or newer**.
2. Grant permissions when prompted:
   - **Screen & System Audio Recording** — required to capture your display via ScreenCaptureKit.
   - **Input Monitoring** — required for the global hold shortcut (defaults to <kbd>Ctrl</kbd>+<kbd>Option</kbd>+<kbd>Space</kbd>). If declined, **Capture now** remains available from the menu bar icon.
3. Click the **menu bar icon** to change the hold shortcut (<kbd>Ctrl</kbd>+<kbd>Option</kbd>+<kbd>Space</kbd>, <kbd>F8</kbd>, <kbd>F9</kbd>, <kbd>F10</kbd>, or <kbd>Caps Lock</kbd>), adjust the hold duration, select your search engine and translation language, toggle **Start at login**, or enable **Hardware acceleration (CoreML)**.

<details>
<summary><strong>Build <code>Screen to Search.app</code> from source (macOS)</strong></summary>

<br />

Install Xcode Command Line Tools and the [Rust toolchain](https://rustup.rs/), then run from the repository root:

```sh
sh macos/build-app.sh
open 'macos/dist/Screen to Search.app'
```

The build script compiles both the native Swift menu bar host and the native Rust `OcrHelper` binary (`sts-ocr-helper`), bundling `libonnxruntime.dylib` and `models/v6` directly inside the `.app` — no Python, OpenCV, or PyInstaller required.

</details>

---

## Linux

The Linux app ([`linux/screen_to_search.py`](linux/screen_to_search.py)) provides the same fullscreen darkened GTK 3 overlay across GNOME, KDE Plasma, X11 desktops, and Wayland compositors. Release archives bundle the native Rust `OcrHelper` (`sts-ocr-helper`) + `libonnxruntime.so` and PP-OCRv6 models (falling back cleanly to Python RapidOCR in source checkouts), with optional local QR detection via `zxing-cpp`.

### Get started

1. Download and extract `ScreenToSearch-linux.zip` from the [Releases page](../../releases) (or clone this repository — keep `linux/models/v6` and `linux/OcrHelper` beside the scripts).
2. Install system packages (names vary by distro; on Debian/Ubuntu install `python3-gi`, `python3-cairo`, `python3-gi-cairo`, `gir1.2-gtk-3.0`, `gir1.2-ayatanaappindicator3-0.1`, plus `wl-clipboard` on Wayland or `xclip` and `python3-xlib` on X11) and optional QR support:

```sh
python3 -m pip install "zxing-cpp>=3.0.0"
# Only needed if running from a source checkout without the bundled Rust OcrHelper:
# python3 -m pip install "rapidocr>=3.10.0" onnxruntime
```

3. Verify your environment and register the desktop launcher:

```sh
python3 linux/screen_to_search.py --check
python3 linux/screen_to_search.py --install-desktop
```

4. Launch **Screen to Search** from your app launcher. The install step copies the scripts and v6 models into your local data directory and creates a desktop identity for XDG portal permissions.

### Session & Portal Compatibility

| Desktop / Session | Fullscreen Capture | Hold Shortcut |
| --- | --- | --- |
| **GNOME 48+ / KDE Wayland** (both portals) | [Screenshot portal](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.Screenshot.html) | [Global Shortcuts portal](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.GlobalShortcuts.html) (`F8` suggested) |
| **Other Wayland** (both portals) | Screenshot portal | Global Shortcuts portal |
| **Wayland without shortcut portal** (e.g. Sway) | Screenshot portal, `grim`, or `spectacle` | Compositor press/release bindings (see below) |
| **X11 desktops** | `maim`, ImageMagick `import`, `gnome-screenshot`, or `spectacle` | X11 key grab via `python3-xlib` (`F8`, `F9`, or `F10` in Settings) |

<details>
<summary><strong>GNOME tray icon, Sway / compositor keybindings, and Linux notes</strong></summary>

<br />

- **GNOME top-bar icon:** Enable [AppIndicator and KStatusNotifierItem Support](https://extensions.gnome.org/extension/615/appindicator-support/). If no AppIndicator tray is available, launching the app again reopens Settings.
- **Wayland / X11 shortcut notes:** On Wayland, the desktop environment controls which shortcuts are permitted. On X11, unbind `F8`, `F9`, or `F10` from any existing desktop shortcut before choosing it in Settings. The Linux shortcut consumes a quick tap rather than replaying it to the focused app.
- **Sway and compositors without a Global Shortcuts portal:** Start the app from its launcher and bind both press and release to its command interface. For [Sway](https://github.com/swaywm/sway/blob/master/sway/sway.5.scd), add the following to `~/.config/sway/config` and reload Sway:

```text
bindsym --no-repeat F8 exec $HOME/.local/share/screen-to-search/launch --shortcut-pressed
bindsym --release F8 exec $HOME/.local/share/screen-to-search/launch --shortcut-released
```

  Other compositors with press/release bindings can call the same two commands. Compositors that only support a single trigger command can bind `launch --capture` for immediate capture (without hold-duration detection).
- **Config & fallback:** Settings are saved in `$XDG_CONFIG_HOME/screen-to-search/settings.json` (or `~/.config/screen-to-search/settings.json`). If GTK is unavailable, a lightweight Tkinter region-capture window remains as a fallback.

</details>

---

## Performance & Architecture

Screen to Search is engineered to stay invisible while idle and respond immediately when invoked:

```mermaid
flowchart LR
    A["Hold Shortcut or Tray"] --> B["Instant Fullscreen Capture"]
    B --> C["Darkened Native Overlay"]
    B --> D["Out-of-Process OCR Worker (PP-OCRv6)"]
    B --> E["Local QR Scanner"]
    D -- "Wave 1: cursor-first, Wave 2: full screen" --> C
    E -- "QR targets" --> C
    C --> F["Copy Text · Copy Image · Search · Translate · Open Link"]
    D -. "60 s idle" .-> G["Auto-exit and 100% RAM Reclaim"]
```

- **Zero background polling:** Windows uses Win32 keyboard hooks and creates the Settings window only when opened; Linux blocks on X11 events or Wayland portals rather than polling; the hold timer runs only while the shortcut is physically held.
- **Cursor-first progressive OCR streaming & 4K/HDR support:** On Windows, captures open immediately via direct `BitBlt` (or DXGI Desktop Duplication with SDR tone-mapping on HDR displays), transfer frames over zero-copy Win32 shared-memory IPC (`CreateFileMappingW`), and stream cursor-first word boxes while the multi-core LPT recognizer pool finishes the rest of the screen. On macOS, `OcrHelper` receives raw in-memory BGRA frames directly over stdin with cursor-first streaming (zero temporary disk files). On 4K and ultrawide displays, high-res overlapping tiles preserve small text and small QR codes across all platforms.
- **Automatic memory reclamation:** On all platforms, OCR models load on demand with ONNX Runtime's CPU memory arena disabled and worker threads sleeping between jobs. After **60 seconds** without recognition, the OCR engine / helper process exits cleanly, releasing 100% of model and inference buffers back to the OS.

---

## Privacy and Limitations

- **Local by design:** Screen capture, PP-OCRv6 text recognition, and QR decoding happen entirely on your machine. Screen to Search never uploads screenshots or telemetry.
- **Explicit browser actions:** Only **Search text**, **Translate**, and QR **Open link** open your default web browser, and only when you explicitly click them.
- **Known limitations:** Very small, heavily stylized, or low-contrast text can occasionally be missed by OCR. On Windows, DRM-protected video or windows with display affinity protection may appear blank in captures.

---

## License

- Application code is licensed under the [**MIT License**](LICENSE).
- Bundled PaddleOCR v6 models and local RapidOcrNet-derived OCR components are licensed under [**Apache 2.0**](APACHE-2.0-LICENSE.txt).
- Additional dependency attributions are listed in [**THIRD_PARTY_LICENSES.txt**](THIRD_PARTY_LICENSES.txt).

*Screen to Search is an independent open-source project and is not affiliated with Google or Samsung.*
