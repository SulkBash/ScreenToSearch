#!/bin/sh
set -eu

repo=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
swift build -c release --package-path "$repo/macos"
binary=$(swift build -c release --package-path "$repo/macos" --show-bin-path)
destination=${1:-"$repo/macos/dist"}
app="$destination/Screen to Search.app"
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources/models/v6" "$app/Contents/Resources/OcrHelper"
cp "$binary/ScreenToSearchMac" "$app/Contents/MacOS/ScreenToSearchMac"
cp "$repo/macos/Info.plist" "$app/Contents/Info.plist"
cp "$repo/macos/Resources/ocr_helper.py" "$repo/linux/v6_ocr.py" \
   "$repo/linux/word_selection.py" "$app/Contents/Resources/"
cp "$repo/LICENSE" "$repo/APACHE-2.0-LICENSE.txt" \
   "$repo/THIRD_PARTY_LICENSES.txt" "$app/Contents/Resources/"

iconset="$repo/macos/.build/ScreenToSearch.iconset"
mkdir -p "$iconset"
for size in 16 32 128 256 512; do
  doubled=$((size * 2))
  sips -z "$size" "$size" "$repo/assets/ScreenToSearch.png" \
    --out "$iconset/icon_${size}x${size}.png" >/dev/null
  sips -z "$doubled" "$doubled" "$repo/assets/ScreenToSearch.png" \
    --out "$iconset/icon_${size}x${size}@2x.png" >/dev/null
done
iconutil -c icns -o "$app/Contents/Resources/ScreenToSearch.icns" "$iconset"

cp "$repo/models/v6/PP-OCRv6_det_small.onnx" \
   "$repo/models/v6/PP-OCRv6_rec_small.onnx" \
   "$repo/models/v6/ppocrv6_small_dict.txt" \
   "$app/Contents/Resources/models/v6/"

# Build native Rust OcrHelper (replaces heavy PyInstaller/Python/OpenCV bundle)
cargo build --release --manifest-path "$repo/rust/Cargo.toml" -p sts-ocr-helper
cp "$repo/rust/target/release/OcrHelper" "$app/Contents/Resources/OcrHelper/OcrHelper"
chmod +x "$app/Contents/Resources/OcrHelper/OcrHelper"

# Bundle official ONNX Runtime dylib beside OcrHelper
arch=$(uname -m)
case "$arch" in
  arm64) ort_arch="arm64" ;;
  x86_64) ort_arch="x86_64" ;;
  *) echo "Unsupported macOS architecture: $arch" >&2; exit 1 ;;
esac
ort_ver="${ORT_VERSION:-1.23.2}"
ort_cache="$repo/macos/.build/ort-${ort_arch}-${ort_ver}"
if [ ! -f "$ort_cache/libonnxruntime.dylib" ]; then
  mkdir -p "$ort_cache"
  curl -fsSL \
    "https://github.com/microsoft/onnxruntime/releases/download/v${ort_ver}/onnxruntime-osx-${ort_arch}-${ort_ver}.tgz" \
    -o "$ort_cache/ort.tgz"
  tar -xzf "$ort_cache/ort.tgz" -C "$ort_cache"
  cp "$ort_cache/onnxruntime-osx-${ort_arch}-${ort_ver}/lib/libonnxruntime.${ort_ver}.dylib" \
    "$ort_cache/libonnxruntime.dylib"
fi
cp "$ort_cache/libonnxruntime.dylib" "$app/Contents/Resources/OcrHelper/libonnxruntime.dylib"

"$app/Contents/MacOS/ScreenToSearchMac" --check
echo "$app"
