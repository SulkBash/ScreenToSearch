<img src="assets/ScreenToSearch.svg" alt="Screen to Search" width="52" height="52" />

# Screen to Search

Hold (or tap) a shortcut key or mouse button to freeze your screen, then select text from anything visible, copy or pin a cutout, pick pixel colors, or scan barcodes and QR codes. Runs locally on Windows, macOS, and Linux with zero telemetry.

[![Watch Screen to Search copy text, capture a freehand cutout, and read a QR code on Windows.](docs/media/walkthrough-cover.webp)](https://cdn.jsdelivr.net/gh/SulkBash/ScreenToSearch@0d79afcdf122c68315cae1a164c5590beebc28e8/docs/media/screen-to-search-demo.mp4)

[Watch walkthrough (1080p, 60 fps)](https://cdn.jsdelivr.net/gh/SulkBash/ScreenToSearch@0d79afcdf122c68315cae1a164c5590beebc28e8/docs/media/screen-to-search-demo.mp4) · [Download MP4 (10 MB)](https://raw.githubusercontent.com/SulkBash/ScreenToSearch/0d79afcdf122c68315cae1a164c5590beebc28e8/docs/media/screen-to-search-demo.mp4) · [Media credits](docs/media/README.md) · [Distribution & Packaging](docs/DISTRIBUTION.md)

## Download

Prebuilt installers, portable archives, package manager manifests, and `SHA256SUMS.txt` (with GitHub SLSA attestations) are on the [Releases page](../../releases).

| Platform | Downloads | Default trigger |
| --- | --- | --- |
| Windows 10 / 11 (x64) | `ScreenToSearch-Setup-win-x64.exe` (installer, no admin) · `ScreenToSearch-win-x64.zip` (portable) | <kbd>Caps Lock</kbd> |
| macOS 14+ (Apple Silicon) | `ScreenToSearch-macos-arm64.zip` | <kbd>Ctrl</kbd>+<kbd>Option</kbd>+<kbd>Space</kbd> |
| macOS 14+ (Intel) | `ScreenToSearch-macos-x64.zip` | <kbd>Ctrl</kbd>+<kbd>Option</kbd>+<kbd>Space</kbd> |
| Linux (Wayland & X11) | `ScreenToSearch-linux-amd64.deb` · `ScreenToSearch-linux.zip` | <kbd>F8</kbd> |

**Package managers:** Scoop (`scoop install https://raw.githubusercontent.com/SulkBash/ScreenToSearch/main/packaging/scoop/screen-to-search.json`), plus ready-to-use **Winget**, **Homebrew Cask**, **AUR**, and **Flatpak** manifests in [`packaging/`](packaging/) (see [docs/DISTRIBUTION.md](docs/DISTRIBUTION.md)).

## Usage

Hold your shortcut (350 ms by default, or set to `0 ms` for instant trigger) or click **Capture** from the tray or menu bar icon to freeze all displays.

- **Smart (`A`)** (default): click a word, double-click a line or block, drag across text, click any highlighted QR code or 1D/2D barcode, or drag an empty area (extracts text if present, otherwise crops the image).
- **Ctrl + drag** in Smart on Windows keeps the exact box you draw, even over text. Drag inside to move the crop or use its eight handles to resize.
- **Text (`T`) and Rect (`R`)** remain separate modes on macOS and Linux.
- **Lasso (`L`)**: draw a smooth freehand cutout with alpha transparency.
- **Color (`E`)**: pixel-accurate eyedropper with an 11×11 magnifying loupe (`Click` copies `#RRGGBB`, `Shift+Click` copies `rgb(r, g, b)`).

From a selection, you can **Copy text**, **Copy image**, **Pin** to screen (`P`), **Save PNG** (`Ctrl+S`), **Search** (Google, Bing, or DuckDuckGo), **Translate** (12 target languages), or use automatic **Open link**, **Email**, and live **color-swatch `#HEX`** actions detected in OCR text. For **QR codes and 1D/2D barcodes** (Data Matrix, Aztec, PDF417, EAN-13/8, UPC-A/E, Code 128/39/93, ITF, Codabar), structured payloads such as **Wi-Fi** (`Copy password` / `Copy SSID`), **vCard**, **mailto:**, **geo:** (`Open map`), and web links get tailored previews and one-click actions.

| Select text (`A`) | Freehand cutout (`L`) |
| --- | --- |
| ![Select the words Eagle Nebula in an image and choose Copy text.](docs/media/demo-smart-text.webp) | ![Press L, trace a pillar of gas and dust, and copy the cutout.](docs/media/demo-lasso-image.webp) |

| Read QR codes & barcodes (`Q`) | Settings |
| --- | --- |
| ![Preview a QR code and copy its GitHub link.](docs/media/demo-qr-code.webp) | ![Settings window preview](docs/media/settings-preview.png) |

### Overlay shortcuts

| Key | Action |
| --- | --- |
| <kbd>A</kbd> / <kbd>L</kbd> / <kbd>E</kbd> | Switch between Smart, Lasso, and Color Eyedropper |
| <kbd>Ctrl</kbd> + drag | Draw an exact rectangle in Smart (Windows) |
| <kbd>Q</kbd> | Select or cycle through detected QR codes and barcodes in Smart mode |
| <kbd>Z</kbd> / hold <kbd>Alt</kbd> | Toggle or peek with the 11×11 pixel magnifying loupe (Windows) |
| <kbd>P</kbd> | Pin the current selection as an always-on-top floating reference window (Windows) |
| <kbd>←</kbd> <kbd>→</kbd> <kbd>↑</kbd> <kbd>↓</kbd> | Move between words (on Windows hold Ctrl with Left or Right to step by character) |
| <kbd>Shift</kbd> + Arrow keys | Extend or shrink a word selection. Add Ctrl for characters on Windows |
| <kbd>Enter</kbd> | Select the focused word. Add Ctrl for a single character on Windows |
| <kbd>Ctrl</kbd>+<kbd>C</kbd> / <kbd>⌘</kbd>+<kbd>C</kbd> | Copy selected code contents, text, or image |
| <kbd>Ctrl</kbd>+<kbd>S</kbd> / <kbd>⌘</kbd>+<kbd>S</kbd> | Save selected cutout as a transparent PNG |
| <kbd>Ctrl</kbd>+<kbd>Z</kbd> / <kbd>⌘</kbd>+<kbd>Z</kbd> | Undo the last selection |
| <kbd>Right-Click</kbd> / <kbd>Delete</kbd> | Clear the current selection (Right-click again closes the overlay) |
| <kbd>Esc</kbd> | Close the overlay |

## Windows

1. Run `ScreenToSearch-Setup-win-x64.exe` (installs per-user with no admin prompt), **or** extract `ScreenToSearch-win-x64.zip` into a permanent folder keeping `onnxruntime.dll` and `models/` beside `ScreenToSearch.exe`.
2. On first launch, a welcome card introduces the shortcut and lets you try a capture immediately. Afterwards, it sits in the system tray:
   - Double-click the tray icon to open **Settings**.
   - Right-click the tray icon for **Open Screen to Search**, **Recent captures** (last 10 items), **Close all pins**, **Settings**, **Check for updates**, or **Exit**.
   - Closing Settings hides the window without quitting the app.
3. In Settings, you can bind any keyboard shortcut or mouse button (<kbd>Middle Click</kbd>, <kbd>Mouse 4</kbd>, <kbd>Mouse 5</kbd>), set hold duration (`0 ms` Instant to `1000 ms`), enable **Pause in fullscreen apps** and per-app exclusions, toggle **Quick-copy on release**, **Recent capture history**, **GPU acceleration (DirectML)**, or **Launch at sign-in**, and install verified updates with one click (checked against `SHA256SUMS.txt`).

Settings are saved to `%LOCALAPPDATA%\CircleToSearch\settings.json`.

<details>
<summary>Build from source and self-tests (Windows)</summary>

Requires Windows 10 or 11 (x64) and the [Rust toolchain](https://rustup.rs/) (stable MSVC). See [rust/README.md](rust/README.md) for the workspace layout.

```powershell
cd rust
cargo test --workspace
cargo build --release -p sts-win
```

Copy `onnxruntime.dll` (ONNX Runtime 1.20+) and `models/v6` next to `rust/target/release/ScreenToSearch.exe`, then launch it.

Built-in self-tests write JSON reports for local verification:

```powershell
.\ScreenToSearch.exe --stage2-selftest .\stage2-report.json
.\ScreenToSearch.exe --ocr-lifecycle-selftest .\ocr-lifecycle-report.json
.\ScreenToSearch.exe --ocr-image-report .\sample.png .\ocr-report.json
```

</details>

## macOS

Requires macOS 14 or newer.

1. Unzip `ScreenToSearch-macos-arm64.zip` (Apple Silicon) or `ScreenToSearch-macos-x64.zip` (Intel) and move **Screen to Search.app** to `/Applications`. (If Gatekeeper warns on this unsigned open-source build, run `xattr -dr com.apple.quarantine "/Applications/Screen to Search.app"`.)
2. Grant permissions when prompted:
   - **Screen & System Audio Recording** for screen capture (ScreenCaptureKit).
   - **Input Monitoring** for the global shortcut (defaults to <kbd>Ctrl</kbd>+<kbd>Option</kbd>+<kbd>Space</kbd>). Without it, **Capture now** still works from the menu bar.
3. Open **Settings…** from the menu bar icon to record any custom shortcut (or Caps Lock), adjust hold duration (`0 ms` Instant to `1000 ms`), choose a search engine and translation language, toggle **Quick-copy on release**, **Start at login**, or **CoreML acceleration**, and check for updates.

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

The Linux app ([linux/screen_to_search.py](linux/screen_to_search.py)) uses GTK 3 on Wayland and X11 and bundles the native Rust `OcrHelper` binary, `libonnxruntime.so`, and PP-OCRv6 models.

- **Debian / Ubuntu:** Install `ScreenToSearch-linux-amd64.deb` directly (`sudo apt install ./ScreenToSearch-linux-amd64.deb`) and launch **Screen to Search** from your application menu.
- **Portable archive / other distros:** Extract `ScreenToSearch-linux.zip`, install system dependencies (`python3-gi`, `python3-cairo`, `python3-gi-cairo`, `gir1.2-gtk-3.0`, `gir1.2-ayatanaappindicator3-0.1`, plus `wl-clipboard` on Wayland or `xclip` and `python3-xlib` on X11), optionally install `zxing-cpp>=3.0.0` for barcode/QR scanning, then run:

```sh
python3 linux/screen_to_search.py --check
python3 linux/screen_to_search.py --install-desktop
```

### Desktop and portal support

| Session | Fullscreen capture | Global shortcut |
| --- | --- | --- |
| GNOME 48+ / KDE Wayland | [Screenshot portal](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.Screenshot.html) | [Global Shortcuts portal](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.GlobalShortcuts.html) (`F8` suggested) |
| Other Wayland (both portals) | Screenshot portal | Global Shortcuts portal |
| Wayland without shortcut portal (e.g. Sway) | Screenshot portal, `grim`, or `spectacle` | Compositor keybindings (see below) |
| X11 | `maim`, ImageMagick `import`, `gnome-screenshot`, or `spectacle` | X11 key grab via `python3-xlib` (custom key recorder in Settings) |

<details>
<summary>GNOME tray icon, Sway bindings, and Linux notes</summary>

- **GNOME top-bar icon:** Install [AppIndicator and KStatusNotifierItem Support](https://extensions.gnome.org/extension/615/appindicator-support/). Without a tray, launching the app again reopens Settings.
- **Sway and compositors without a Global Shortcuts portal:** Start the app from its launcher and bind press and release events in `~/.config/sway/config`:

```text
bindsym --no-repeat F8 exec $HOME/.local/share/screen-to-search/launch --shortcut-pressed
bindsym --release F8 exec $HOME/.local/share/screen-to-search/launch --shortcut-released
```

  If your compositor only supports a single press binding, use `launch --capture` to capture immediately without hold detection.
- **Config and fallback:** Settings are stored in `$XDG_CONFIG_HOME/screen-to-search/settings.json` (or `~/.config/screen-to-search/settings.json`).

</details>

## Privacy and notes

- Screen capture, PP-OCRv6 text recognition (LTR, RTL Arabic/Hebrew, and vertical CJK), pixel color sampling, and 1D/2D barcode/QR decoding all run locally. No screenshots or telemetry are sent anywhere.
- **Search**, **Translate**, **Open link**, **Email**, **Open map**, and **Check for updates** make network requests only when you explicitly invoke them.
- On Windows, the OCR worker loads models on demand, pre-warms during shortcut holds, and exits after 60 seconds of inactivity. It detects text once per frame and streams nearby words first. Very small text on 4K and ultrawide screens can lose detail when the frame is scaled down. Windows HDR displays are tone-mapped via DXGI.
- Very small, heavily stylized, or low-contrast text can be missed by OCR. On Windows, DRM-protected video and windows with display affinity protection appear blank in captures.

## License

- Application code: [MIT License](LICENSE)
- Bundled PaddleOCR v6 models and RapidOcrNet-derived components: [Apache 2.0](APACHE-2.0-LICENSE.txt)
- Third-party attributions: [THIRD_PARTY_LICENSES.txt](THIRD_PARTY_LICENSES.txt)

Screen to Search is an independent open-source project and is not affiliated with Google or Samsung.
