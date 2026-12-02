"""Exercise the real decoder against padded, screenshot-style image buffers."""

import importlib.util
from pathlib import Path
import sys
from types import SimpleNamespace
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from qr_codes import find_qr_codes, web_link


class QrCodeTests(unittest.TestCase):
    def test_web_link_validation(self):
        self.assertEqual(web_link("https://example.com/a%20b#here"), "https://example.com/a%20b#here")
        for contents in ("https:/example.com", "https://", "https://[oops", "https://a\nb.com",
                         "https://foo\\bar", "mailto:user@example.com", "file:///home/user/file"):
            self.assertIsNone(web_link(contents))

    @unittest.skipUnless(importlib.util.find_spec("zxingcpp"), "zxing-cpp is not installed")
    def test_decodes_multiple_qr_codes_and_keeps_their_coordinates(self):
        import zxingcpp

        width, height, channels = 301, 210, 3
        rowstride = (width * channels + 3) & ~3
        pixels = bytearray(b"\xff" * ((height - 1) * rowstride + width * channels))
        link, text = "https://example.com/screen", "  Scan these words  "
        for payload, (left, top) in ((link, (25, 13)), (text, (164, 95))):
            code = zxingcpp.create_barcode(payload, zxingcpp.BarcodeFormat.QRCode)
            image = memoryview(code.to_image(scale=3))
            rows, columns = image.shape
            luminance = image.tobytes()
            for y in range(rows):
                for x in range(columns):
                    value = luminance[y * columns + x]
                    offset = (top + y) * rowstride + (left + x) * channels
                    pixels[offset:offset + channels] = bytes((value,)) * channels
        pixbuf = SimpleNamespace(get_width=lambda: width, get_height=lambda: height,
                                 get_n_channels=lambda: channels, get_rowstride=lambda: rowstride,
                                 get_pixels=lambda: pixels)
        codes = find_qr_codes(pixbuf)
        self.assertEqual([code.text for code in codes], [link, text])
        for code, (x, y) in zip(codes, ((65, 53), (204, 135))):
            left, top, right, bottom = code.bounds
            self.assertTrue(left < x < right and top < y < bottom, code)
