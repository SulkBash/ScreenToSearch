#!/usr/bin/env python3
"""Return PP-OCRv6 word boxes as JSON for the macOS overlay."""

import contextlib
import json
from pathlib import Path
import select
import sys

here = Path(__file__).resolve().parent
sys.path.insert(0, str(here))
sys.path.insert(0, str(here.parents[1] / "linux"))

from v6_ocr import IDLE_SECONDS, recognize_words


def _serialize(words):
    return [{"text": word.text, "x": word.x, "y": word.y,
             "width": word.width, "height": word.height,
             "line": list(word.line), "spaceBefore": word.space_before,
             "characters": [{"text": char.text, "x": char.x, "y": char.y,
                             "width": char.width, "height": char.height}
                            for char in word.characters]}
            for word in words]


def _serve():
    """Keep the OCR runtime warm across captures and exit after IDLE_SECONDS of inactivity."""
    real_stdout = sys.stdout
    stdin = sys.stdin
    while True:
        ready, _, _ = select.select([stdin], [], [], IDLE_SECONDS)
        if not ready:
            return
        line = stdin.readline()
        if not line:
            return
        image_path = line.strip()
        if not image_path:
            continue
        try:
            with contextlib.redirect_stdout(sys.stderr):
                words = recognize_words(image_path)
            payload = {"words": _serialize(words)}
        except Exception as exc:
            payload = {"error": str(exc)}
        real_stdout.write(json.dumps(payload, ensure_ascii=False) + "\n")
        real_stdout.flush()


def main():
    if len(sys.argv) == 2 and sys.argv[1] == "--serve":
        _serve()
        return
    if len(sys.argv) != 2:
        raise SystemExit("usage: ocr_helper.py [--serve | image.png]")
    with contextlib.redirect_stdout(sys.stderr):
        words = recognize_words(sys.argv[1])
    print(json.dumps(_serialize(words), ensure_ascii=False))


if __name__ == "__main__":
    main()
