"""Render the README motion demos and Settings UI preview for Screen to Search.

The Wikipedia-based demos use a credited screenshot of "Pillars of Creation".
The overlay and Settings surfaces are faithfully reconstructed from the native
Rust Win32 UI (rust/crates/sts-win/src/overlay.rs and settings_ui.rs); these
animations are illustrated reconstructions rather than screen recordings.

Requires Pillow and FFmpeg (with libx264) on PATH.
"""

from __future__ import annotations

import argparse
import math
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

from PIL import Image, ImageDraw, ImageFilter, ImageFont


ROOT = Path(__file__).resolve().parents[1]
MEDIA = ROOT / "docs" / "media"
ASSETS = ROOT / "assets"
REFERENCE = MEDIA / "wikipedia-reference.png"
LOGO_PATH = ASSETS / "ScreenToSearch.png"

GIF_PATH = MEDIA / "illustrated-walkthrough.gif"
VIDEO_PATH = MEDIA / "screen-to-search-demo.mp4"
SMART_TEXT_GIF = MEDIA / "demo-smart-text.gif"
LASSO_GIF = MEDIA / "demo-lasso-image.gif"
QR_GIF = MEDIA / "demo-qr-code.gif"
SETTINGS_PNG = MEDIA / "settings-preview.png"

PAGE_W, PAGE_H = 1136, 639
OUTPUT_W, OUTPUT_H = 1116, 618
FPS = 24
MAIN_DURATION = 19.2

# Pixel-measured word boxes on the 1010x568 Wikipedia reference image
HUBBLE_WORDS = [
    (393, 162, 446, 182),  # Hubble
    (449, 162, 496, 182),  # Space
    (497, 162, 572, 182),  # Telescope
]
INTERSTELLAR_WORDS = [
    (233, 188, 308, 208),  # interstellar
    (310, 188, 338, 208),  # gas
    (341, 188, 369, 208),  # and
    (372, 188, 404, 208),  # dust
]
NUMBER_WORD = (252, 214, 342, 234)  # 6,500-7,000 (11 chars)

IMAGE_BOX = (652, 168, 987, 487)
LASSO_MAIN = [
    (668, 184), (748, 174), (848, 175), (945, 196),
    (982, 265), (985, 365), (972, 456), (924, 485),
    (815, 487), (702, 482), (656, 438), (654, 332),
    (656, 235), (668, 184),
]

# Native v0.8 Win32 overlay palette (matches rust/crates/sts-win/src/overlay.rs)
PANEL_BG = (28, 34, 50)
PANEL_BORDER = (53, 65, 81)
BTN_DEFAULT = (51, 70, 111)
BTN_HOVER = (64, 88, 138)
BTN_ACTIVE = (67, 112, 196)
BTN_BORDER = (82, 108, 160)
TEXT_PRIMARY = (242, 246, 252)
TEXT_MUTED = (146, 157, 173)
OUTLINE_BLUE = (45, 105, 244)
HIGHLIGHT_BLUE = (120, 175, 255)
QR_CYAN = (104, 218, 255)
QR_EDGE = (20, 26, 41)


def get_font(size: int, bold: bool = False) -> ImageFont.FreeTypeFont:
    files = (
        ["C:/Windows/Fonts/segoeuib.ttf", "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf"]
        if bold
        else ["C:/Windows/Fonts/segoeui.ttf", "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf"]
    )
    for name in files:
        if Path(name).exists():
            return ImageFont.truetype(name, size)
    raise RuntimeError("Segoe UI or DejaVu Sans is required to render the demos")


def get_mono_font(size: int) -> ImageFont.FreeTypeFont:
    for name in (
        "C:/Windows/Fonts/consola.ttf",
        "C:/Windows/Fonts/segoeui.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf",
    ):
        if Path(name).exists():
            return ImageFont.truetype(name, size)
    return get_font(size)


FONTS = {size: get_font(size) for size in (11, 12, 13, 14, 15, 16, 17, 18, 20, 22, 24, 26, 28)}
BOLD = {size: get_font(size, True) for size in (11, 12, 13, 14, 15, 16, 18, 20, 22, 24, 26, 28, 34, 38, 44, 48)}
MONO = {size: get_mono_font(size) for size in (11, 12, 13, 14)}


def clamp(value: float, low: float = 0.0, high: float = 1.0) -> float:
    return max(low, min(high, value))


def ease(value: float) -> float:
    value = clamp(value)
    return value * value * (3.0 - 2.0 * value)


def tween(time: float, start: float, end: float) -> float:
    if end <= start:
        return 1.0 if time >= end else 0.0
    return ease((time - start) / (end - start))


def lerp_point(a: tuple[float, float], b: tuple[float, float], amount: float) -> tuple[float, float]:
    return (a[0] + (b[0] - a[0]) * amount, a[1] + (b[1] - a[1]) * amount)


def centered(
    draw: ImageDraw.ImageDraw,
    rect: tuple[float, float, float, float],
    text: str,
    font: ImageFont.FreeTypeFont,
    fill: str | tuple[int, ...],
) -> None:
    left, top, right, bottom = rect
    box = draw.textbbox((0, 0), text, font=font)
    draw.text(
        ((left + right - (box[2] - box[0])) / 2, (top + bottom - (box[3] - box[1])) / 2 - box[1]),
        text,
        font=font,
        fill=fill,
    )


def left_vcentered(
    draw: ImageDraw.ImageDraw,
    rect: tuple[float, float, float, float],
    text: str,
    font: ImageFont.FreeTypeFont,
    fill: str | tuple[int, ...],
) -> None:
    left, top, _, bottom = rect
    box = draw.textbbox((0, 0), text, font=font)
    draw.text((left, (top + bottom - (box[3] - box[1])) / 2 - box[1]), text, font=font, fill=fill)


def right_vcentered(
    draw: ImageDraw.ImageDraw,
    rect: tuple[float, float, float, float],
    text: str,
    font: ImageFont.FreeTypeFont,
    fill: str | tuple[int, ...],
) -> None:
    _, top, right, bottom = rect
    box = draw.textbbox((0, 0), text, font=font)
    draw.text((right - (box[2] - box[0]), (top + bottom - (box[3] - box[1])) / 2 - box[1]), text, font=font, fill=fill)


# ---------------------------------------------------------------------------
# Pure-Python ISO/IEC 18004 QR Code encoder (Version 3-L, 29x29, up to 53B)
# ---------------------------------------------------------------------------

def _gf_mul(a: int, b: int) -> int:
    res = 0
    while b:
        if b & 1:
            res ^= a
        a <<= 1
        if a & 0x100:
            a ^= 0x11D
        b >>= 1
    return res


def _rs_encode(data: list[int], nsym: int) -> list[int]:
    gen = [1]
    for i in range(nsym):
        # Multiply gen by (x - alpha^i)
        alpha_i = 1
        for _ in range(i):
            alpha_i = _gf_mul(alpha_i, 2)
        nxt = [0] * (len(gen) + 1)
        for j, g in enumerate(gen):
            nxt[j] ^= g
            nxt[j + 1] ^= _gf_mul(g, alpha_i)
        gen = nxt
    rem = list(data) + [0] * nsym
    for i in range(len(data)):
        coef = rem[i]
        if coef != 0:
            for j in range(1, len(gen)):
                rem[i + j] ^= _gf_mul(gen[j], coef)
    return rem[len(data):]


def _format_bits(ecc_bits: int, mask: int) -> int:
    data = (ecc_bits << 3) | mask
    rem = data << 10
    for i in range(14, 9, -1):
        if rem & (1 << i):
            rem ^= 0x537 << (i - 10)
    return ((data << 10) | rem) ^ 0x5412


def make_qr_matrix(payload: str) -> list[list[int]]:
    """Generate a valid Version 3-L (29x29) QR code matrix for up to 53 UTF-8 bytes."""
    raw = payload.encode("utf-8")
    if len(raw) > 53:
        raise ValueError("Payload exceeds Version 3-L capacity (53 bytes)")

    bits: list[int] = []
    # Mode indicator: Byte (0100)
    for b in (0, 1, 0, 0):
        bits.append(b)
    # Character count (8 bits for V1-V9 byte mode)
    for shift in range(7, -1, -1):
        bits.append((len(raw) >> shift) & 1)
    # Payload bytes
    for byte in raw:
        for shift in range(7, -1, -1):
            bits.append((byte >> shift) & 1)
    # Terminator (up to 4 zeros)
    for _ in range(min(4, 55 * 8 - len(bits))):
        bits.append(0)
    while len(bits) % 8:
        bits.append(0)

    codewords = [
        sum(bits[i + k] << (7 - k) for k in range(8))
        for i in range(0, len(bits), 8)
    ]
    pad_cycle = (0xEC, 0x11)
    idx = 0
    while len(codewords) < 55:
        codewords.append(pad_cycle[idx % 2])
        idx += 1

    ec = _rs_encode(codewords, 15)
    stream_bits: list[int] = []
    for cw in codewords + ec:
        for shift in range(7, -1, -1):
            stream_bits.append((cw >> shift) & 1)
    stream_bits.extend([0] * 7)  # 7 remainder bits for Version 3

    size = 29
    grid: list[list[int | None]] = [[None] * size for _ in range(size)]
    is_func = [[False] * size for _ in range(size)]

    def set_func(r: int, c: int, val: int) -> None:
        if 0 <= r < size and 0 <= c < size:
            grid[r][c] = val
            is_func[r][c] = True

    # Finder patterns + separators
    for fr, fc in ((0, 0), (0, size - 7), (size - 7, 0)):
        for dr in range(-1, 8):
            for dc in range(-1, 8):
                r, c = fr + dr, fc + dc
                if 0 <= r < size and 0 <= c < size:
                    in_outer = 0 <= dr <= 6 and 0 <= dc <= 6
                    dark = in_outer and (
                        dr in (0, 6) or dc in (0, 6) or (2 <= dr <= 4 and 2 <= dc <= 4)
                    )
                    set_func(r, c, 1 if dark else 0)

    # Alignment pattern at (22, 22) for Version 3
    for dr in range(-2, 3):
        for dc in range(-2, 3):
            dark = max(abs(dr), abs(dc)) != 1
            set_func(22 + dr, 22 + dc, 1 if dark else 0)

    # Timing patterns
    for i in range(8, size - 8):
        set_func(6, i, 1 if i % 2 == 0 else 0)
        set_func(i, 6, 1 if i % 2 == 0 else 0)

    # Dark module
    set_func(size - 8, 8, 1)

    # Reserve format info strips
    for i in range(9):
        if i != 6:
            is_func[8][i] = True
            is_func[i][8] = True
    for i in range(8):
        is_func[8][size - 1 - i] = True
    for i in range(7):
        is_func[size - 1 - i][8] = True

    # Place data bits in upward/downward zigzag
    bit_idx = 0
    upward = True
    col = size - 1
    while col > 0:
        if col == 6:
            col -= 1
        rows = range(size - 1, -1, -1) if upward else range(size)
        for row in rows:
            for dc in (0, -1):
                c = col + dc
                if not is_func[row][c]:
                    grid[row][c] = stream_bits[bit_idx] if bit_idx < len(stream_bits) else 0
                    bit_idx += 1
        upward = not upward
        col -= 2

    # Apply mask pattern 2 (c % 3 == 0) — balanced, crisp look
    mask = 2
    final = [[0] * size for _ in range(size)]
    for r in range(size):
        for c in range(size):
            val = grid[r][c] or 0
            if not is_func[r][c] and (c % 3 == 0):
                val ^= 1
            final[r][c] = val

    # Write format info (ECC L = 01, mask = 2)
    fmt = _format_bits(0b01, mask)
    coords_a = [
        (8, 0), (8, 1), (8, 2), (8, 3), (8, 4), (8, 5), (8, 7), (8, 8),
        (7, 8), (5, 8), (4, 8), (3, 8), (2, 8), (1, 8), (0, 8),
    ]
    coords_b = [
        (size - 1, 8), (size - 2, 8), (size - 3, 8), (size - 4, 8),
        (size - 5, 8), (size - 6, 8), (size - 7, 8),
        (8, size - 8), (8, size - 7), (8, size - 6), (8, size - 5),
        (8, size - 4), (8, size - 3), (8, size - 2), (8, size - 1),
    ]
    for i in range(15):
        bit = (fmt >> (14 - i)) & 1
        ra, ca = coords_a[i]
        rb, cb = coords_b[i]
        final[ra][ca] = bit
        final[rb][cb] = bit

    return final


def render_qr_image(payload: str, module_px: int = 5, quiet: int = 3) -> Image.Image:
    matrix = make_qr_matrix(payload)
    n = len(matrix)
    side = (n + 2 * quiet) * module_px
    img = Image.new("RGB", (side, side), "white")
    draw = ImageDraw.Draw(img)
    for r, row in enumerate(matrix):
        for c, bit in enumerate(row):
            if bit:
                x0 = (c + quiet) * module_px
                y0 = (r + quiet) * module_px
                draw.rectangle((x0, y0, x0 + module_px - 1, y0 + module_px - 1), fill=(15, 22, 34))
    return img


# ---------------------------------------------------------------------------
# Shared UI drawing helpers (matching native v0.8 Win32 overlay.rs)
# ---------------------------------------------------------------------------

def dim_image(img: Image.Image, amount: float) -> Image.Image:
    """Match overlay.rs create_frame_dibs dimming (150/255 brightness at amount=1)."""
    if amount <= 0.001:
        return img.copy()
    black = Image.new("RGB", img.size, (0, 0, 0))
    return Image.blend(img, black, clamp(amount) * (105.0 / 255.0))


def draw_cursor(
    draw: ImageDraw.ImageDraw,
    point: tuple[float, float],
    time: float,
    click_moments: tuple[float, ...] = (),
) -> None:
    x, y = point
    for moment in click_moments:
        age = time - moment
        if 0.0 <= age < 0.34:
            p = age / 0.34
            radius = 5 + 18 * p
            draw.ellipse(
                (x - radius, y - radius, x + radius, y + radius),
                outline=(140, 196, 255),
                width=2,
            )
    pts = [
        (x + 1, y + 1),
        (x + 1, y + 23),
        (x + 7, y + 18),
        (x + 12, y + 27),
        (x + 16, y + 25),
        (x + 11, y + 16),
        (x + 20, y + 16),
    ]
    draw.polygon([(px + 2, py + 2) for px, py in pts], fill=(12, 18, 30))
    draw.polygon(pts, fill=(255, 255, 255), outline=(14, 24, 42), width=2)


def draw_toolbar(page: Image.Image, active_mode: str = "Smart (A)", x: int = 14, y: int = 14, scale: float = 1.0) -> None:
    draw = ImageDraw.Draw(page)
    bw, bh, gap, pad = round(92 * scale), round(32 * scale), round(6 * scale), round(7 * scale)
    labels = ("Smart (A)", "Text (T)", "Close")
    pw = pad * 2 + bw * len(labels) + gap * (len(labels) - 1)
    ph = pad * 2 + bh
    draw.rounded_rectangle((x, y, x + pw, y + ph), radius=round(10 * scale), fill=PANEL_BG, outline=PANEL_BORDER, width=1)
    font = BOLD[13] if scale >= 0.95 else BOLD[12]
    for i, label in enumerate(labels):
        bx = x + pad + i * (bw + gap)
        by = y + pad
        is_active = label == active_mode
        fill = BTN_ACTIVE if is_active else BTN_DEFAULT
        outline = (158, 198, 255) if is_active else BTN_BORDER
        draw.rounded_rectangle((bx, by, bx + bw, by + bh), radius=round(7 * scale), fill=fill, outline=outline, width=1)
        centered(draw, (bx, by, bx + bw, by + bh), label, font, TEXT_PRIMARY)


def draw_action_bar(
    page: Image.Image,
    x: int,
    y: int,
    active: str | None = None,
    labels: tuple[str, ...] = ("Search text", "Translate", "Copy text", "Copy image"),
    scale: float = 1.0,
) -> dict[str, tuple[float, float]]:
    draw = ImageDraw.Draw(page)
    bw, bh, gap, pad = round(108 * scale), round(33 * scale), round(6 * scale), round(7 * scale)
    pw = pad * 2 + bw * len(labels) + gap * (len(labels) - 1)
    ph = pad * 2 + bh
    x = max(10, min(page.width - pw - 10, x))
    y = max(10, min(page.height - ph - 10, y))
    draw.rounded_rectangle((x, y, x + pw, y + ph), radius=round(10 * scale), fill=PANEL_BG, outline=PANEL_BORDER, width=1)
    font = FONTS[13] if scale >= 0.95 else FONTS[12]
    centers: dict[str, tuple[float, float]] = {}
    for i, label in enumerate(labels):
        bx = x + pad + i * (bw + gap)
        by = y + pad
        sel = label == active
        fill = BTN_ACTIVE if sel else BTN_DEFAULT
        outline = (182, 214, 255) if sel else BTN_BORDER
        draw.rounded_rectangle((bx, by, bx + bw, by + bh), radius=round(7 * scale), fill=fill, outline=outline, width=1)
        centered(draw, (bx, by, bx + bw, by + bh), label, font, TEXT_PRIMARY)
        centers[label] = (bx + bw / 2, by + bh / 2)
    return centers


def draw_qr_panel(
    page: Image.Image,
    x: int,
    y: int,
    qr_text: str,
    active: str | None = None,
) -> dict[str, tuple[float, float]]:
    draw = ImageDraw.Draw(page)
    pw, ph = 304, 102
    x = max(10, min(page.width - pw - 10, x))
    y = max(10, min(page.height - ph - 10, y))
    draw.rounded_rectangle((x, y, x + pw, y + ph), radius=10, fill=PANEL_BG, outline=PANEL_BORDER, width=1)
    # Preview text box matching overlay.rs rgb(20, 26, 41)
    draw.rounded_rectangle((x + 8, y + 8, x + pw - 8, y + 52), radius=6, fill=QR_EDGE, outline=(42, 54, 76), width=1)
    left_vcentered(draw, (x + 16, y + 10, x + pw - 16, y + 50), qr_text, MONO[11], (178, 224, 255))

    centers: dict[str, tuple[float, float]] = {}
    labels = ("Open link", "Copy contents")
    bw = (pw - 24) // 2
    by = y + 60
    bh = 33
    for i, label in enumerate(labels):
        bx = x + 8 + i * (bw + 8)
        sel = label == active
        fill = BTN_ACTIVE if sel else BTN_DEFAULT
        outline = (182, 214, 255) if sel else BTN_BORDER
        draw.rounded_rectangle((bx, by, bx + bw, by + bh), radius=7, fill=fill, outline=outline, width=1)
        centered(draw, (bx, by, bx + bw, by + bh), label, FONTS[13], TEXT_PRIMARY)
        centers[label] = (bx + bw / 2, by + bh / 2)
    return centers


def draw_key_hint(page: Image.Image, label: str, progress: float | None = None) -> None:
    draw = ImageDraw.Draw(page)
    font = BOLD[13]
    tb = draw.textbbox((0, 0), label, font=font)
    tw = tb[2] - tb[0]
    w = max(54, tw + 30)
    h = 38
    x = page.width - w - 18
    y = 16
    draw.rounded_rectangle((x, y, x + w, y + h), radius=9, fill=(21, 33, 54), outline=(112, 168, 245), width=2)
    if progress is not None and progress > 0.02:
        fill_w = max(8, round((w - 8) * clamp(progress)))
        draw.rounded_rectangle((x + 4, y + h - 7, x + 4 + fill_w, y + h - 3), radius=2, fill=(104, 218, 255))
        centered(draw, (x, y, x + w, y + h - 5), label, font, "#eaf3ff")
    else:
        centered(draw, (x, y, x + w, y + h), label, font, "#eaf3ff")


def draw_toast(page: Image.Image, text: str, alpha: float) -> Image.Image:
    if alpha <= 0.02:
        return page
    overlay = Image.new("RGBA", page.size, (0, 0, 0, 0))
    draw = ImageDraw.Draw(overlay)
    font = BOLD[13]
    tb = draw.textbbox((0, 0), text, font=font)
    w = (tb[2] - tb[0]) + 34
    h = 34
    # Place cleanly in top-right (never overlaps top-left toolbar or bottom action/QR bars)
    x = page.width - w - 18
    y = 16
    a_bg = round(236 * clamp(alpha))
    a_bd = round(225 * clamp(alpha))
    a_tx = round(255 * clamp(alpha))
    draw.rounded_rectangle((x, y, x + w, y + h), radius=17, fill=(20, 32, 52, a_bg), outline=(104, 185, 255, a_bd), width=1)
    draw.ellipse((x + 12, y + 12, x + 20, y + 20), fill=(115, 222, 208, a_tx))
    left_vcentered(draw, (x + 26, y, x + w - 10, y + h), text, font, (242, 246, 252, a_tx))
    return Image.alpha_composite(page.convert("RGBA"), overlay).convert("RGB")


def draw_word_selection(page: Image.Image, reference: Image.Image, boxes: list[tuple[int, int, int, int]]) -> Image.Image:
    if not boxes:
        return page
    for box in boxes:
        page.paste(reference.crop(box), box[:2])
    tint = Image.new("RGBA", page.size, (0, 0, 0, 0))
    td = ImageDraw.Draw(tint)
    for box in boxes:
        td.rectangle(box, fill=(67, 132, 255, 86))
    page = Image.alpha_composite(page.convert("RGBA"), tint).convert("RGB")
    draw = ImageDraw.Draw(page)
    for l, t, r, b in boxes:
        draw.rectangle((l, t, r, b), outline=HIGHLIGHT_BLUE, width=2)
        if r - l > 3 and b - t > 3:
            draw.rectangle((l + 1, t + 1, r - 1, b - 1), outline="white", width=1)
    return page


def draw_dashed_path(draw: ImageDraw.ImageDraw, points: list[tuple[float, float]]) -> None:
    for first, second in zip(points, points[1:]):
        dx, dy = second[0] - first[0], second[1] - first[1]
        length = math.hypot(dx, dy)
        if not length:
            continue
        for offset in range(0, math.ceil(length), 13):
            a = offset / length
            b = min((offset + 7) / length, 1.0)
            draw.line(
                (first[0] + dx * a, first[1] + dy * a, first[0] + dx * b, first[1] + dy * b),
                fill=(255, 255, 255),
                width=3,
            )


def partial_polyline(points: list[tuple[float, float]], fraction: float) -> list[tuple[float, float]]:
    if fraction <= 0:
        return [points[0]]
    if fraction >= 1:
        return list(points)
    scaled = fraction * (len(points) - 1)
    idx = min(int(scaled), len(points) - 2)
    return list(points[: idx + 1]) + [lerp_point(points[idx], points[idx + 1], ease(scaled - idx))]


def interpolate_path(movements: list[tuple[float, float, tuple[float, float], tuple[float, float]]], time: float) -> tuple[float, float] | None:
    if not movements or time < movements[0][0]:
        return None
    last = movements[0][2]
    for start, end, a, b in movements:
        if time < start:
            return last
        if time < end:
            return lerp_point(a, b, tween(time, start, end))
        last = b
    return last


# ---------------------------------------------------------------------------
# 1. Main Hero Walkthrough (MP4 + GIF)
# ---------------------------------------------------------------------------

class MainWalkthroughRenderer:
    def __init__(self) -> None:
        self.reference = Image.open(REFERENCE).convert("RGB")
        if self.reference.size != (1010, 568):
            raise ValueError("The reference screenshot must be 1010x568 pixels")
        self.logo = Image.open(LOGO_PATH).convert("RGBA").resize((76, 76), Image.Resampling.LANCZOS)
        self.lasso_mask = Image.new("L", self.reference.size, 0)
        ImageDraw.Draw(self.lasso_mask).polygon(LASSO_MAIN, fill=255)

    def _cursor(self, t: float) -> tuple[float, float] | None:
        if t < 2.75 or t >= 16.5:
            return None
        moves = [
            (2.75, 3.40, (700, 290), (400, 172)),  # Move to "Hubble"
            (3.55, 4.55, (400, 172), (566, 172)),  # Drag across "Hubble Space Telescope"
            (4.90, 5.45, (566, 172), (484, 217)),  # Move to Copy text
            (6.85, 7.30, (484, 217), (256, 217)),  # Move to Search text
            (8.60, 9.05, (256, 217), (370, 217)),  # Move to Translate
            (10.35, 11.15, (370, 217), LASSO_MAIN[0]),  # Move to nebula top-left
        ]
        if t < 11.40:
            return interpolate_path(moves, t)
        if t < 13.40:
            return partial_polyline(LASSO_MAIN, clamp((t - 11.40) / 2.0))[-1]
        if t < 14.35:
            return lerp_point(LASSO_MAIN[-1], (912, 524), tween(t, 13.70, 14.35))
        return (912, 524)

    def _page(self, t: float) -> Image.Image:
        dim_amt = tween(t, 1.05, 1.75)
        page = dim_image(self.reference, dim_amt)

        # Smart word selection: Hubble Space Telescope
        if 3.20 <= t < 3.55:
            # Hover focus on "Hubble"
            draw = ImageDraw.Draw(page)
            draw.rectangle(HUBBLE_WORDS[0], outline="white", width=1)
        elif 3.55 <= t < 10.55:
            prog = tween(t, 3.55, 4.55)
            cur_x = 400 + (566 - 400) * prog
            selected = [b for b in HUBBLE_WORDS if b[0] <= cur_x + 4]
            page = draw_word_selection(page, self.reference, selected)
            if t >= 4.65:
                active = (
                    "Copy text" if 5.45 <= t < 6.85
                    else "Search text" if 7.30 <= t < 8.60
                    else "Translate" if 9.05 <= t < 10.35
                    else None
                )
                draw_action_bar(page, 195, 194, active=active)

        # Lasso image selection around Pillars of Creation
        if 11.40 <= t < 16.55:
            if t < 13.40:
                pts = partial_polyline(LASSO_MAIN, clamp((t - 11.40) / 2.0))
                draw_dashed_path(ImageDraw.Draw(page), pts)
            else:
                page.paste(self.reference, (0, 0), self.lasso_mask)
                draw = ImageDraw.Draw(page)
                draw.line(LASSO_MAIN, fill=OUTLINE_BLUE, width=5, joint="curve")
                draw.line(LASSO_MAIN, fill=(255, 255, 255), width=2, joint="curve")
                if t >= 13.55:
                    active = "Copy image" if 14.35 <= t < 16.10 else None
                    draw_action_bar(page, 515, 500, active=active)

        # Cursor
        pt = self._cursor(t)
        if pt is not None:
            draw_cursor(ImageDraw.Draw(page), pt, t, click_moments=(3.55, 5.45, 7.30, 9.05, 11.40, 14.35))

        # Subtle camera push during text selection for readability
        zoom = 1.0 + 0.17 * tween(t, 2.75, 3.55) * (1.0 - tween(t, 10.25, 11.05))
        if zoom > 1.001:
            w, h = page.size
            cw, ch = w / zoom, h / zoom
            left = max(0.0, min(w - cw, 475 - cw / 2))
            top = max(0.0, min(h - ch, 215 - ch / 2))
            page = page.crop((round(left), round(top), round(left + cw), round(top + ch)))
            page = page.resize((w, h), Image.Resampling.BICUBIC)

        # Toolbar & Keycaps (pinned in screen coordinates)
        if 1.55 <= t < 16.55:
            draw_toolbar(page, active_mode="Smart (A)" if t < 10.70 else "")

        if 0.45 <= t < 2.25:
            hold_p = clamp((t - 0.55) / 0.85)
            draw_key_hint(page, "HOLD CAPS LOCK", progress=hold_p)
        elif 10.65 <= t < 12.15:
            draw_key_hint(page, "L · LASSO")

        # Action feedback toasts
        toast_text = None
        toast_alpha = 0.0
        if 5.55 <= t < 6.80:
            toast_text = 'Copied "Hubble Space Telescope"'
            toast_alpha = tween(t, 5.55, 5.75) * (1.0 - tween(t, 6.55, 6.80))
        elif 7.40 <= t < 8.55:
            toast_text = "Searching Google…"
            toast_alpha = tween(t, 7.40, 7.60) * (1.0 - tween(t, 8.30, 8.55))
        elif 9.15 <= t < 10.30:
            toast_text = "Opening Google Translate…"
            toast_alpha = tween(t, 9.15, 9.35) * (1.0 - tween(t, 10.05, 10.30))
        elif 14.45 <= t < 16.25:
            toast_text = "Copied cutout image to clipboard"
            toast_alpha = tween(t, 14.45, 14.65) * (1.0 - tween(t, 15.95, 16.25))
        if toast_text and toast_alpha > 0.02:
            page = draw_toast(page, toast_text, toast_alpha)

        return page

    def frame(self, t: float) -> Image.Image:
        page = self._page(t).resize((PAGE_W, PAGE_H), Image.Resampling.BICUBIC)
        if t >= 16.55:
            alpha = tween(t, 16.55, 17.20)
            veil = Image.new("RGBA", (PAGE_W, PAGE_H), (10, 15, 25, round(226 * alpha)))
            page = Image.alpha_composite(page.convert("RGBA"), veil).convert("RGB")
            if alpha > 0.15:
                logo_layer = Image.new("RGBA", (PAGE_W, PAGE_H), (0, 0, 0, 0))
                logo = self.logo.copy()
                # Fade logo
                r, g, b, a = logo.split()
                a = a.point(lambda v: round(v * alpha))
                logo = Image.merge("RGBA", (r, g, b, a))
                logo_layer.paste(logo, ((PAGE_W - 76) // 2, 168), logo)
                page = Image.alpha_composite(page.convert("RGBA"), logo_layer).convert("RGB")
                draw = ImageDraw.Draw(page)
                centered(draw, (0, 260, PAGE_W, 326), "See it. Select it. Do more.", BOLD[44], "#ffffff")
                centered(
                    draw,
                    (0, 332, PAGE_W, 368),
                    "COPY TEXT   ·   SEARCH   ·   TRANSLATE   ·   COPY IMAGE   ·   QR CODES",
                    BOLD[15],
                    "#a9c8f7",
                )
                centered(
                    draw,
                    (0, 378, PAGE_W, 408),
                    "100% Local PP-OCRv6   ·   Windows   ·   macOS   ·   Linux",
                    FONTS[15],
                    "#7d92b0",
                )
        return page.crop((10, 10, 10 + OUTPUT_W, 10 + OUTPUT_H))


# ---------------------------------------------------------------------------
# 2. Mini-Demo A: Smart Word & Precision Character Selection (720x420)
# ---------------------------------------------------------------------------

class SmartTextDemoRenderer:
    W, H = 720, 420
    DURATION = 8.4

    def __init__(self) -> None:
        ref = Image.open(REFERENCE).convert("RGB")
        # Crop tightly on the left article column so text is super legible
        self.crop_origin = (24, 92)
        crop = ref.crop((24, 92, 624, 442))  # 600x350 -> scale 1.2x -> 720x420
        self.scale = 1.2
        self.bg = crop.resize((self.W, self.H), Image.Resampling.LANCZOS)
        self.dimmed = dim_image(self.bg, 1.0)

    def _box(self, b: tuple[int, int, int, int]) -> tuple[int, int, int, int]:
        ox, oy = self.crop_origin
        s = self.scale
        return (
            round((b[0] - ox) * s),
            round((b[1] - oy) * s),
            round((b[2] - ox) * s),
            round((b[3] - oy) * s),
        )

    def frame(self, t: float) -> Image.Image:
        page = self.dimmed.copy()
        words = [self._box(w) for w in INTERSTELLAR_WORDS]
        num = self._box(NUMBER_WORD)

        # Phase 1 (0.0 - 4.1s): Smart mode word drag across "interstellar gas and dust"
        if t < 4.10:
            draw_toolbar(page, active_mode="Smart (A)", x=14, y=14, scale=0.92)
            if 0.65 <= t < 4.10:
                prog = tween(t, 0.65, 1.85)
                cur_x = words[0][0] + (words[-1][2] - words[0][0]) * prog
                sel = [b for b in words if b[0] <= cur_x + 4]
                page = draw_word_selection(page, self.bg, sel)
            if t >= 1.95:
                active = "Copy text" if 2.65 <= t < 3.90 else None
                draw_action_bar(page, 180, words[0][3] + 14, active=active, scale=0.90)
            if 2.75 <= t < 3.95:
                a = tween(t, 2.75, 2.95) * (1.0 - tween(t, 3.70, 3.95))
                page = draw_toast(page, 'Copied "interstellar gas and dust"', a)
            moves = [
                (0.15, 0.55, (480, 260), (words[0][0] + 6, (words[0][1] + words[0][3]) / 2)),
                (0.65, 1.85, (words[0][0] + 6, (words[0][1] + words[0][3]) / 2), (words[-1][2] - 4, (words[0][1] + words[0][3]) / 2)),
                (2.10, 2.65, (words[-1][2] - 4, (words[0][1] + words[0][3]) / 2), (432, words[0][3] + 35)),
            ]
            pt = interpolate_path(moves, t)
            if pt:
                draw_cursor(ImageDraw.Draw(page), pt, t, click_moments=(0.65, 2.65))

        # Phase 2 (4.1 - 8.4s): Text (T) mode character-level precision on "6,500-7,000"
        else:
            draw_toolbar(page, active_mode="Text (T)", x=14, y=14, scale=0.92)
            if 4.10 <= t < 5.30:
                draw_key_hint(page, "T · TEXT MODE")
            if 4.95 <= t < 8.40:
                # Select characters smoothly across "6,500-7,000" (11 chars)
                n_chars = 11
                step = (num[2] - num[0]) / n_chars
                prog = tween(t, 4.95, 6.25)
                chosen = max(1, min(n_chars, round(1 + prog * (n_chars - 1))))
                char_box = (num[0], num[1], round(num[0] + chosen * step), num[3])
                page = draw_word_selection(page, self.bg, [char_box])
                # Crisp character cursor tick
                if t < 6.35:
                    cx = round(num[0] + chosen * step)
                    ImageDraw.Draw(page).line((cx, num[1] - 2, cx, num[3] + 2), fill=(255, 255, 255), width=2)
            if t >= 6.35:
                active = "Search text" if 7.00 <= t < 8.20 else None
                draw_action_bar(page, 180, num[3] + 14, active=active, scale=0.90)
            if 7.10 <= t < 8.25:
                a = tween(t, 7.10, 7.30) * (1.0 - tween(t, 8.00, 8.25))
                page = draw_toast(page, 'Searching "6,500–7,000"…', a)
            moves = [
                (4.30, 4.85, (432, 220), (num[0] + 4, (num[1] + num[3]) / 2)),
                (4.95, 6.25, (num[0] + 4, (num[1] + num[3]) / 2), (num[2] - 2, (num[1] + num[3]) / 2)),
                (6.45, 7.00, (num[2] - 2, (num[1] + num[3]) / 2), (235, num[3] + 35)),
            ]
            pt = interpolate_path(moves, t)
            if pt:
                draw_cursor(ImageDraw.Draw(page), pt, t, click_moments=(4.95, 7.00))

        return page


# ---------------------------------------------------------------------------
# 3. Mini-Demo B: Freehand Circle / Lasso Image Capture (720x420)
# ---------------------------------------------------------------------------

class LassoDemoRenderer:
    W, H = 720, 420
    DURATION = 6.8

    def __init__(self) -> None:
        ref = Image.open(REFERENCE).convert("RGB")
        # Crop around the right side featuring the Pillars of Creation photograph
        self.crop_origin = (410, 108)
        crop = ref.crop((410, 108, 1010, 458 + 50))  # 600x400 -> keep aspect -> 600x350
        crop = ref.crop((410, 132, 1010, 482))
        self.crop_origin = (410, 132)
        self.scale = 1.2
        self.bg = crop.resize((self.W, self.H), Image.Resampling.LANCZOS)
        self.dimmed = dim_image(self.bg, 1.0)
        # Organic circle/lasso around the left & middle nebula pillars
        raw_pts = [
            (680, 198), (748, 178), (838, 190), (888, 248),
            (922, 315), (945, 398), (924, 464), (835, 474),
            (722, 470), (664, 424), (656, 336), (660, 248),
            (680, 198),
        ]
        ox, oy = self.crop_origin
        self.lasso = [(round((x - ox) * self.scale), round((y - oy) * self.scale)) for x, y in raw_pts]
        self.mask = Image.new("L", (self.W, self.H), 0)
        ImageDraw.Draw(self.mask).polygon(self.lasso, fill=255)

    def frame(self, t: float) -> Image.Image:
        page = self.dimmed.copy()
        draw_toolbar(page, active_mode="", x=14, y=14, scale=0.92)
        if 0.25 <= t < 1.90:
            draw_key_hint(page, "L · LASSO")

        if 1.00 <= t < 3.45:
            pts = partial_polyline(self.lasso, clamp((t - 1.00) / 2.45))
            draw_dashed_path(ImageDraw.Draw(page), pts)
            cur = pts[-1]
        elif t >= 3.45:
            page.paste(self.bg, (0, 0), self.mask)
            draw = ImageDraw.Draw(page)
            draw.line(self.lasso, fill=OUTLINE_BLUE, width=5, joint="curve")
            draw.line(self.lasso, fill=(255, 255, 255), width=2, joint="curve")
            active = "Copy image" if 4.55 <= t < 6.40 else None
            centers = draw_action_bar(page, 180, 355, active=active, scale=0.90)
            target = centers["Copy image"]
            cur = lerp_point(self.lasso[-1], target, tween(t, 3.80, 4.55))
            if 4.65 <= t < 6.45:
                a = tween(t, 4.65, 4.85) * (1.0 - tween(t, 6.15, 6.45))
                page = draw_toast(page, "Cutout image copied to clipboard", a)
        else:
            cur = lerp_point((230, 260), self.lasso[0], tween(t, 0.25, 0.90))

        if t >= 0.25:
            draw_cursor(ImageDraw.Draw(page), cur, t, click_moments=(1.00, 4.55))
        return page


# ---------------------------------------------------------------------------
# 4. Mini-Demo C: Instant Local QR Code Detection (720x420)
# ---------------------------------------------------------------------------

class QrDemoRenderer:
    W, H = 720, 420
    DURATION = 7.4
    PAYLOAD = "https://github.com/SulkBash/ScreenToSearch"

    def __init__(self) -> None:
        self.bg = self._build_scene()
        self.qr_rect = (464, 114, 629, 279)  # exact 165x165 QR card cutout

    def _build_scene(self) -> Image.Image:
        img = Image.new("RGB", (self.W, self.H), (16, 22, 33))
        draw = ImageDraw.Draw(img)
        # Subtle mock browser / desktop window showing a clean project card with a real QR code
        draw.rounded_rectangle((36, 44, self.W - 36, self.H - 36), radius=14, fill=(24, 32, 46), outline=(48, 62, 84), width=1)
        # Window top bar
        draw.rounded_rectangle((36, 44, self.W - 36, 80), radius=14, fill=(30, 40, 58))
        draw.rectangle((37, 68, self.W - 37, 81), fill=(30, 40, 58))
        draw.line((37, 81, self.W - 37, 81), fill=(48, 62, 84), width=1)
        # Traffic lights / URL bar
        for i, c in enumerate(((236, 106, 94), (244, 191, 79), (97, 197, 84))):
            cx = 56 + i * 16
            draw.ellipse((cx - 5, 57, cx + 5, 67), fill=c)
        draw.rounded_rectangle((130, 51, 560, 73), radius=6, fill=(19, 26, 38), outline=(46, 58, 78), width=1)
        left_vcentered(draw, (142, 51, 550, 73), "github.com/SulkBash/ScreenToSearch", MONO[11], (156, 174, 198))

        # Left column text on the card
        if LOGO_PATH.exists():
            logo = Image.open(LOGO_PATH).convert("RGBA").resize((42, 42), Image.Resampling.LANCZOS)
            img.paste(logo, (68, 112), logo)
        draw.text((122, 114), "Screen to Search", font=BOLD[22], fill=(242, 246, 252))
        draw.text((122, 142), "v0.8.1 · Cross-platform local OCR", font=FONTS[13], fill=(142, 165, 196))

        lines = [
            "Scan or click any QR code on screen",
            "to preview its contents and open links",
            "immediately — decoded 100% locally",
            "with zero screenshots uploaded.",
        ]
        for i, line in enumerate(lines):
            draw.text((68, 186 + i * 24), line, font=FONTS[14], fill=(196, 209, 226))

        # Tag pills
        pills = ("Local QR", "Smart Mode", "Press Q")
        px = 68
        for pill in pills:
            tb = draw.textbbox((0, 0), pill, font=BOLD[12])
            pw = (tb[2] - tb[0]) + 22
            draw.rounded_rectangle((px, 304, px + pw, 330), radius=13, fill=(32, 47, 72), outline=(66, 96, 142), width=1)
            centered(draw, (px, 304, px + pw, 330), pill, BOLD[12], (164, 206, 255))
            px += pw + 10

        # Right column: real scannable QR code card
        qr_img = render_qr_image(self.PAYLOAD, module_px=5, quiet=2).resize((165, 165), Image.Resampling.NEAREST)
        draw.rounded_rectangle((454, 104, 639, 326), radius=12, fill=(32, 42, 60), outline=(58, 74, 98), width=1)
        img.paste(qr_img, (464, 114))
        centered(draw, (454, 286, 639, 318), "Release & Source QR", FONTS[13], (164, 182, 206))
        return img

    def frame(self, t: float) -> Image.Image:
        dim_amt = tween(t, 0.70, 1.35)
        page = dim_image(self.bg, dim_amt)

        if t >= 1.25:
            draw_toolbar(page, active_mode="Smart (A)", x=14, y=14, scale=0.92)

        if 0.25 <= t < 1.75:
            draw_key_hint(page, "HOLD CAPS LOCK", progress=clamp((t - 0.35) / 0.75))

        # Smart mode instantly highlights the QR code as a bright cutout with cyan border!
        if t >= 1.55:
            l, tp, r, b = self.qr_rect
            page.paste(self.bg.crop(self.qr_rect), (l, tp))
            draw = ImageDraw.Draw(page)
            is_active = t >= 2.75
            # Outer dark edge + cyan/white inner border matching overlay.rs lines 803-831
            draw.rectangle((l - 2, tp - 2, r + 2, b + 2), outline=QR_EDGE, width=5)
            draw.rectangle((l, tp, r, b), outline=(255, 255, 255) if is_active else QR_CYAN, width=2)

        # Click QR code -> dark QR preview popup panel opens
        centers: dict[str, tuple[float, float]] = {}
        if t >= 3.25:
            active_btn = "Open link" if 4.85 <= t < 6.80 else None
            centers = draw_qr_panel(page, 376, 292, self.PAYLOAD, active=active_btn)

        # Toast when Open link clicked
        if 4.95 <= t < 6.95:
            a = tween(t, 4.95, 5.15) * (1.0 - tween(t, 6.60, 6.95))
            page = draw_toast(page, "Opened link in browser", a)

        # Cursor trajectory
        open_target = centers.get("Open link", (455, 368))
        moves = [
            (2.00, 2.85, (280, 240), (546, 196)),
            (3.75, 4.65, (546, 196), open_target),
        ]
        pt = interpolate_path(moves, t)
        if pt is not None:
            draw_cursor(ImageDraw.Draw(page), pt, t, click_moments=(3.20, 4.85))
        return page


# ---------------------------------------------------------------------------
# 5. Native Rust Win32 Settings Window Preview (matching settings_ui.rs)
# ---------------------------------------------------------------------------

def render_settings_preview() -> None:
    """Render a pixel-faithful 2x supersampled preview of the v0.8 Win32 Settings UI."""
    S = 2  # 2x supersampling for ultra-crisp edges & typography
    WIN_W, WIN_H = 690, 440
    PAD_X, PAD_Y = 65, 50
    CANVAS_W, CANVAS_H = WIN_W + PAD_X * 2, WIN_H + PAD_Y * 2

    # Soft dark slate gradient backdrop (looks great on both GitHub Light & Dark themes)
    canvas = Image.new("RGBA", (CANVAS_W * S, CANVAS_H * S), (16, 21, 30, 255))
    cdraw = ImageDraw.Draw(canvas)
    for y in range(CANVAS_H * S):
        frac = y / (CANVAS_H * S)
        r = round(18 + 8 * frac)
        g = round(24 + 10 * frac)
        b = round(36 + 14 * frac)
        cdraw.line((0, y, CANVAS_W * S, y), fill=(r, g, b, 255))

    # Subtle ambient glow behind the window
    glow = Image.new("RGBA", (CANVAS_W * S, CANVAS_H * S), (0, 0, 0, 0))
    ImageDraw.Draw(glow).ellipse(
        (PAD_X * S - 60, PAD_Y * S - 80, (PAD_X + WIN_W) * S + 60, (PAD_Y + WIN_H) * S + 40),
        fill=(56, 108, 196, 36),
    )
    glow = glow.filter(ImageFilter.GaussianBlur(radius=48 * S))
    canvas = Image.alpha_composite(canvas, glow)

    # Drop shadow
    shadow = Image.new("RGBA", (CANVAS_W * S, CANVAS_H * S), (0, 0, 0, 0))
    ImageDraw.Draw(shadow).rounded_rectangle(
        (PAD_X * S, (PAD_Y + 12) * S, (PAD_X + WIN_W) * S, (PAD_Y + WIN_H + 12) * S),
        radius=12 * S,
        fill=(0, 0, 0, 145),
    )
    shadow = shadow.filter(ImageFilter.GaussianBlur(radius=22 * S))
    canvas = Image.alpha_composite(canvas, shadow)

    # Render the actual 690x440 window at 2x scale (exact coords/colors from settings_ui.rs)
    win = Image.new("RGBA", (WIN_W * S, WIN_H * S), (11, 14, 19, 255))
    d = ImageDraw.Draw(win)

    f_title = get_font(22 * S, bold=True)
    f_section = get_font(18 * S, bold=True)
    f_label = get_font(13 * S, bold=True)
    f_body = get_font(14 * S, bold=False)
    f_small = get_font(12 * S, bold=False)

    def rbox(x: int, y: int, w: int, h: int, rad: int, fill: tuple[int, int, int], border: tuple[int, int, int]) -> None:
        d.rounded_rectangle(
            (x * S, y * S, (x + w) * S, (y + h) * S),
            radius=rad * S,
            fill=fill,
            outline=border,
            width=S,
        )

    # Title bar
    left_vcentered(d, (28 * S, 8 * S, 240 * S, 42 * S), "Settings", f_title, (242, 246, 252))
    # Caption minimize & close icons
    mx, my = (WIN_W - 69) * S, 22 * S
    d.line((mx - 5 * S, my, mx + 6 * S, my), fill=(220, 229, 242), width=S)
    cx, cy = (WIN_W - 23) * S, 22 * S
    d.line((cx - 5 * S, cy - 5 * S, cx + 5 * S, cy + 5 * S), fill=(220, 229, 242), width=S)
    d.line((cx + 5 * S, cy - 5 * S, cx - 5 * S, cy + 5 * S), fill=(220, 229, 242), width=S)

    # Left & Right cards
    rbox(22, 58, 315, 360, 14, (21, 27, 35), (40, 51, 65))
    rbox(353, 58, 315, 360, 14, (21, 27, 35), (40, 51, 65))

    # --- Left Card: Activation ---
    left_vcentered(d, (42 * S, 78 * S, 240 * S, 106 * S), "Activation", f_section, (242, 246, 252))
    if LOGO_PATH.exists():
        logo = Image.open(LOGO_PATH).convert("RGBA").resize((32 * S, 32 * S), Image.Resampling.LANCZOS)
        win.paste(logo, (285 * S, 76 * S), logo)

    left_vcentered(d, (42 * S, 132 * S, 200 * S, 154 * S), "Shortcut key", f_label, (198, 210, 226))
    rbox(245, 128, 72, 28, 9, (27, 34, 44), (53, 65, 81))
    centered(d, (245 * S, 128 * S, 317 * S, 156 * S), "Remove", f_small, (242, 246, 252))

    # Shortcut button ("Caps Lock")
    rbox(42, 164, 275, 40, 9, (27, 34, 44), (53, 65, 81))
    centered(d, (42 * S, 164 * S, 317 * S, 204 * S), "Caps Lock", f_label, (242, 246, 252))

    # Hold duration + slider (350 ms)
    left_vcentered(d, (42 * S, 244 * S, 212 * S, 264 * S), "Hold duration", f_label, (198, 210, 226))
    right_vcentered(d, (220 * S, 244 * S, 317 * S, 264 * S), "350 ms", f_small, (156, 195, 255))

    slider_x, slider_y, slider_w, slider_h = 42, 268, 275, 28
    pad = 10
    scy = slider_y + slider_h // 2
    track_w = slider_w - pad * 2
    ratio = (350 - 200) / 800.0
    thumb_x = slider_x + pad + round(ratio * track_w)
    rbox(slider_x + pad, scy - 2, track_w, 4, 2, (54, 66, 82), (54, 66, 82))
    rbox(slider_x + pad, scy - 2, thumb_x - (slider_x + pad), 4, 2, (109, 164, 245), (109, 164, 245))
    d.ellipse(
        ((thumb_x - 9) * S, (scy - 9) * S, (thumb_x + 9) * S, (scy + 9) * S),
        fill=(236, 244, 255),
        outline=(141, 185, 252),
        width=2 * S,
    )

    # Divider
    d.rectangle((42 * S, 316 * S, 317 * S, 317 * S), fill=(44, 57, 73))

    # Launch at sign-in toggle (enabled)
    tx, ty, tw, th = 42, 345, 43, 25
    rbox(tx, ty, tw, th, th // 2, (77, 130, 213), (77, 130, 213))
    d.ellipse(((tx + tw - 22) * S, (ty + 3) * S, (tx + tw - 3) * S, (ty + 22) * S), fill=(255, 255, 255))
    left_vcentered(d, (98 * S, 338 * S, 318 * S, 358 * S), "Launch at sign-in", f_label, (198, 210, 226))
    left_vcentered(d, (98 * S, 359 * S, 318 * S, 377 * S), "Keep the app ready in the tray", f_small, (146, 157, 173))

    # --- Right Card: Text and search ---
    left_vcentered(d, (373 * S, 78 * S, 633 * S, 106 * S), "Text and search", f_section, (242, 246, 252))
    left_vcentered(d, (373 * S, 126 * S, 633 * S, 146 * S), "Read text with", f_label, (198, 210, 226))
    left_vcentered(d, (373 * S, 150 * S, 648 * S, 170 * S), "Automatic multilingual OCR (PP-OCRv6)", f_small, (146, 157, 173))

    def draw_dropdown(x: int, y: int, w: int, h: int, value: str) -> None:
        rbox(x, y, w, h, 9, (27, 34, 44), (53, 65, 81))
        d.line(((x + w - 35) * S, (y + 8) * S, (x + w - 35) * S, (y + h - 8) * S), fill=(48, 59, 73), width=S)
        cx_d = (x + w - 18) * S
        cy_d = (y + h // 2) * S
        d.line([(cx_d - 4 * S, cy_d - 2 * S), (cx_d, cy_d + 2 * S), (cx_d + 4 * S, cy_d - 2 * S)], fill=(168, 182, 201), width=2 * S)
        left_vcentered(d, ((x + 12) * S, y * S, (x + w - 40) * S, (y + h) * S), value, f_body, (242, 246, 252))

    left_vcentered(d, (373 * S, 186 * S, 633 * S, 206 * S), "Search with", f_label, (198, 210, 226))
    draw_dropdown(373, 212, 275, 40, "Google")

    left_vcentered(d, (373 * S, 268 * S, 633 * S, 288 * S), "Translate to", f_label, (198, 210, 226))
    draw_dropdown(373, 294, 275, 40, "English")

    # Apply DWM rounded window mask + subtle outer border
    mask = Image.new("L", (WIN_W * S, WIN_H * S), 0)
    ImageDraw.Draw(mask).rounded_rectangle((0, 0, WIN_W * S - 1, WIN_H * S - 1), radius=10 * S, fill=255)
    win_rounded = Image.new("RGBA", (WIN_W * S, WIN_H * S), (0, 0, 0, 0))
    win_rounded.paste(win, (0, 0), mask)
    ImageDraw.Draw(win_rounded).rounded_rectangle(
        (0, 0, WIN_W * S - 1, WIN_H * S - 1),
        radius=10 * S,
        outline=(52, 66, 84, 255),
        width=S,
    )

    canvas.alpha_composite(win_rounded, (PAD_X * S, PAD_Y * S))
    out = canvas.convert("RGB").resize((CANVAS_W, CANVAS_H), Image.Resampling.LANCZOS)
    out.save(SETTINGS_PNG, optimize=True)
    print(f"Wrote {SETTINGS_PNG} ({SETTINGS_PNG.stat().st_size:,} bytes)")


# ---------------------------------------------------------------------------
# FFmpeg encoding helpers
# ---------------------------------------------------------------------------

def encode_gif_from_frames(
    render_fn,
    width: int,
    height: int,
    duration: float,
    gif_path: Path,
    fps: int = 12,
    scale_w: int | None = None,
    max_colors: int = 128,
    mp4_path: Path | None = None,
    mp4_fps: int = 24,
) -> None:
    if not shutil.which("ffmpeg"):
        raise RuntimeError("FFmpeg must be installed and available on PATH")

    if mp4_path is not None:
        cmd = [
            "ffmpeg", "-hide_banner", "-loglevel", "error", "-y",
            "-f", "rawvideo", "-vcodec", "rawvideo", "-pix_fmt", "rgb24",
            "-s", f"{width}x{height}", "-r", str(mp4_fps), "-i", "-", "-an",
            "-c:v", "libx264", "-preset", "medium", "-crf", "19",
            "-pix_fmt", "yuv420p", "-movflags", "+faststart", str(mp4_path),
        ]
        proc = subprocess.Popen(cmd, stdin=subprocess.PIPE)
        try:
            total = round(duration * mp4_fps)
            for i in range(total):
                proc.stdin.write(render_fn(i / mp4_fps).tobytes())
            proc.stdin.close()
            if proc.wait() != 0:
                raise RuntimeError(f"FFmpeg could not encode {mp4_path}")
        except BaseException:
            proc.kill()
            proc.wait()
            raise
        print(f"Wrote {mp4_path} ({mp4_path.stat().st_size:,} bytes)")

        scale_expr = f",scale={scale_w}:-2:flags=lanczos" if scale_w else ""
        filters = (
            f"[0:v]fps={fps}{scale_expr},split[a][b];"
            f"[a]palettegen=stats_mode=diff:max_colors={max_colors}[p];"
            "[b][p]paletteuse=dither=bayer:bayer_scale=3:diff_mode=rectangle"
        )
        subprocess.run(
            ["ffmpeg", "-hide_banner", "-loglevel", "error", "-y", "-i", str(mp4_path),
             "-filter_complex", filters, "-loop", "0", str(gif_path)],
            check=True,
        )
        print(f"Wrote {gif_path} ({gif_path.stat().st_size:,} bytes)")
        return

    # Direct rawvideo -> palette-optimized GIF for compact mini-demos
    with tempfile.TemporaryDirectory() as tmp:
        tmp_mp4 = Path(tmp) / "clip.mp4"
        cmd = [
            "ffmpeg", "-hide_banner", "-loglevel", "error", "-y",
            "-f", "rawvideo", "-vcodec", "rawvideo", "-pix_fmt", "rgb24",
            "-s", f"{width}x{height}", "-r", str(fps), "-i", "-", "-an",
            "-c:v", "libx264", "-preset", "fast", "-crf", "16",
            "-pix_fmt", "yuv420p", str(tmp_mp4),
        ]
        proc = subprocess.Popen(cmd, stdin=subprocess.PIPE)
        try:
            total = round(duration * fps)
            for i in range(total):
                proc.stdin.write(render_fn(i / fps).tobytes())
            proc.stdin.close()
            if proc.wait() != 0:
                raise RuntimeError(f"FFmpeg could not encode temporary clip for {gif_path}")
        except BaseException:
            proc.kill()
            proc.wait()
            raise

        scale_expr = f"scale={scale_w}:-2:flags=lanczos," if scale_w else ""
        filters = (
            f"[0:v]{scale_expr}split[a][b];"
            f"[a]palettegen=stats_mode=diff:max_colors={max_colors}[p];"
            "[b][p]paletteuse=dither=bayer:bayer_scale=3:diff_mode=rectangle"
        )
        subprocess.run(
            ["ffmpeg", "-hide_banner", "-loglevel", "error", "-y", "-i", str(tmp_mp4),
             "-filter_complex", filters, "-loop", "0", str(gif_path)],
            check=True,
        )
        print(f"Wrote {gif_path} ({gif_path.stat().st_size:,} bytes)")


def render_preview_sheet() -> Path:
    main_r = MainWalkthroughRenderer()
    times = (0.85, 4.4, 5.9, 9.5, 12.6, 14.9, 17.8)
    thumbs: list[Image.Image] = [
        main_r.frame(t).resize((420, 232), Image.Resampling.LANCZOS) for t in times
    ]
    # Add key frames from mini-demos
    st_r = SmartTextDemoRenderer()
    ls_r = LassoDemoRenderer()
    qr_r = QrDemoRenderer()
    thumbs.append(st_r.frame(7.2).resize((420, 232), Image.Resampling.LANCZOS))
    thumbs.append(qr_r.frame(5.2).resize((420, 232), Image.Resampling.LANCZOS))
    thumbs.append(ls_r.frame(4.8).resize((420, 232), Image.Resampling.LANCZOS))

    cols = 3
    rows = math.ceil(len(thumbs) / cols)
    sheet = Image.new("RGB", (cols * 420, rows * 232), "#0b1220")
    for idx, im in enumerate(thumbs):
        sheet.paste(im, ((idx % cols) * 420, (idx // cols) * 232))
    out = Path(tempfile.gettempdir()) / "screen-to-search-motion-preview.png"
    sheet.save(out)
    print(f"Wrote contact sheet: {out}")
    return out


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--preview", action="store_true", help="render a contact sheet only")
    parser.add_argument(
        "--only",
        choices=("main", "smart", "lasso", "qr", "settings"),
        help="render only a single demo asset",
    )
    args = parser.parse_args()

    if args.preview:
        render_preview_sheet()
        return

    if args.only in (None, "settings"):
        render_settings_preview()

    if args.only in (None, "main"):
        main_r = MainWalkthroughRenderer()
        encode_gif_from_frames(
            main_r.frame,
            OUTPUT_W,
            OUTPUT_H,
            MAIN_DURATION,
            GIF_PATH,
            fps=10,
            scale_w=880,
            max_colors=96,
            mp4_path=VIDEO_PATH,
            mp4_fps=FPS,
        )

    if args.only in (None, "smart"):
        st_r = SmartTextDemoRenderer()
        encode_gif_from_frames(
            st_r.frame, st_r.W, st_r.H, st_r.DURATION, SMART_TEXT_GIF, fps=12, scale_w=640, max_colors=96
        )

    if args.only in (None, "lasso"):
        ls_r = LassoDemoRenderer()
        encode_gif_from_frames(
            ls_r.frame, ls_r.W, ls_r.H, ls_r.DURATION, LASSO_GIF, fps=12, scale_w=640, max_colors=112
        )

    if args.only in (None, "qr"):
        qr_r = QrDemoRenderer()
        encode_gif_from_frames(
            qr_r.frame, qr_r.W, qr_r.H, qr_r.DURATION, QR_GIF, fps=12, scale_w=640, max_colors=96
        )


if __name__ == "__main__":
    try:
        main()
    except (OSError, RuntimeError, subprocess.CalledProcessError, ValueError) as exc:
        print(f"Demo render failed: {exc}", file=sys.stderr)
        sys.exit(1)
