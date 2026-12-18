"""Exercise the packaged native Rust macOS OCR helper (one-shot and --serve)."""

import json
import os
from pathlib import Path
import subprocess


repo = Path(__file__).resolve().parents[2]
resources = repo / "macos" / "dist" / "Screen to Search.app" / "Contents" / "Resources"
helper = resources / "OcrHelper" / "OcrHelper"
assert helper.is_file(), f"Missing packaged OCR helper: {helper}"
dylib = resources / "OcrHelper" / "libonnxruntime.dylib"
assert dylib.is_file(), f"Missing bundled ONNX Runtime dylib: {dylib}"

sample = repo / "docs" / "media" / "wikipedia-reference.png"
assert sample.is_file(), f"Missing reference test image: {sample}"

env = os.environ.copy()
env["SCREEN_TO_SEARCH_MODEL_DIR"] = str(resources / "models" / "v6")

# 1. One-shot mode
result = subprocess.run(
    [str(helper), str(sample)],
    capture_output=True,
    text=True,
    env=env,
    check=True,
    timeout=90,
)
words = json.loads(result.stdout)
joined = " ".join(word["text"] for word in words)
assert "Pillars" in joined and "Creation" in joined and "Hubble" in joined, joined[:300]
pillars = next(word for word in words if word["text"] == "Pillars")
assert "".join(char["text"] for char in pillars["characters"]) == "Pillars", pillars
assert isinstance(pillars["line"], list) and len(pillars["line"]) == 3, pillars

# 2. Persistent --serve mode
proc = subprocess.Popen(
    [str(helper), "--serve"],
    stdin=subprocess.PIPE,
    stdout=subprocess.PIPE,
    stderr=subprocess.PIPE,
    text=True,
    env=env,
)
try:
    assert proc.stdin is not None and proc.stdout is not None
    proc.stdin.write(f"{sample}\n")
    proc.stdin.flush()
    line = proc.stdout.readline()
    payload = json.loads(line)
    assert "error" not in payload, payload
    served_words = payload["words"]
    assert len(served_words) == len(words), (len(served_words), len(words))
    proc.stdin.close()
    proc.wait(timeout=15)
finally:
    if proc.poll() is None:
        proc.kill()

print(f"Packaged native Rust macOS OCR helper recognized {len(words)} words (one-shot + --serve OK)")
