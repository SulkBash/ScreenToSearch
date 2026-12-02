"""Local QR decoding for captured GTK pixbufs."""

from dataclasses import dataclass
from urllib.parse import urlsplit


def web_link(text):
    if any(char.isspace() or not char.isprintable() or char == "\\" for char in text):
        return None
    try:
        url = urlsplit(text)
        if url.scheme in ("http", "https") and url.hostname:
            return text
    except ValueError:
        pass
    return None


@dataclass(frozen=True)
class QrCode:
    text: str
    bounds: tuple[int, int, int, int]


def find_qr_codes(pixbuf):
    import zxingcpp

    width, height = pixbuf.get_width(), pixbuf.get_height()
    channels = pixbuf.get_n_channels()
    stride = pixbuf.get_rowstride()
    pixels = pixbuf.get_pixels()
    # GTK can omit the final row's padding, while ZXing's buffer view expects full strides.
    if len(pixels) < stride * height:
        pixels += b"\0" * (stride * height - len(pixels))
    layout = zxingcpp.ImageFormat.RGBA if channels == 4 else zxingcpp.ImageFormat.RGB
    view = zxingcpp.ImageView(memoryview(pixels), width, height, layout, stride, channels)
    results = zxingcpp.read_barcodes(view, formats=zxingcpp.BarcodeFormat.QRCode,
                                    text_mode=zxingcpp.TextMode.Plain)
    codes = []
    for result in results:
        if not result.text:
            continue
        pos = result.position
        points = (pos.top_left, pos.top_right, pos.bottom_left, pos.bottom_right)
        left, top = min(p.x for p in points), min(p.y for p in points)
        right, bottom = max(p.x for p in points), max(p.y for p in points)
        padding = max(2, round(min(right - left, bottom - top) * 0.04))
        bounds = (max(0, left - padding), max(0, top - padding),
                  min(width, right + padding), min(height, bottom + padding))
        codes.append(QrCode(result.text, bounds))
    return sorted(codes, key=lambda code: (code.bounds[1], code.bounds[0]))
