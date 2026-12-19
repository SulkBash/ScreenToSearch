"""Capture native Screen to Search overlays and edit the README films on Windows.

See docs/media/README.md for prerequisites and regeneration instructions.
"""

from __future__ import annotations

import argparse
import json
import math
import os
import subprocess
import tempfile
from functools import lru_cache
from pathlib import Path

import cv2
import numpy as np
from PIL import Image, ImageDraw, ImageFilter, ImageFont

ROOT = Path(__file__).resolve().parents[1]
MEDIA = ROOT / "docs" / "media"
ASSETS = ROOT / "assets"
REFERENCE = MEDIA / "webb-pillars.webp"
LOGO_PATH = ASSETS / "ScreenToSearch.png"
VIDEO_PATH = MEDIA / "screen-to-search-demo.mp4"
SETTINGS_PNG = MEDIA / "settings-preview.png"
FPS = 60


@lru_cache(None)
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
    draw.text(
        (right - (box[2] - box[0]), (top + bottom - (box[3] - box[1])) / 2 - box[1]),
        text,
        font=font,
        fill=fill,
    )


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
    return rem[len(data) :]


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

    codewords = [sum(bits[i + k] << (7 - k) for k in range(8)) for i in range(0, len(bits), 8)]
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
                    dark = in_outer and (dr in (0, 6) or dc in (0, 6) or (2 <= dr <= 4 and 2 <= dc <= 4))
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
        (8, 0),
        (8, 1),
        (8, 2),
        (8, 3),
        (8, 4),
        (8, 5),
        (8, 7),
        (8, 8),
        (7, 8),
        (5, 8),
        (4, 8),
        (3, 8),
        (2, 8),
        (1, 8),
        (0, 8),
    ]
    coords_b = [
        (size - 1, 8),
        (size - 2, 8),
        (size - 3, 8),
        (size - 4, 8),
        (size - 5, 8),
        (size - 6, 8),
        (size - 7, 8),
        (8, size - 8),
        (8, size - 7),
        (8, size - 6),
        (8, size - 5),
        (8, size - 4),
        (8, size - 3),
        (8, size - 2),
        (8, size - 1),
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


SCENES = ("smart", "lasso", "qr")
WORK = Path(tempfile.gettempdir()) / "sts-native-film"
INK = "#142238"
PAPER = "#faf6ed"
PAYLOAD = "https://github.com/SulkBash/ScreenToSearch"


def prepare():
    """Make the source material the Windows overlay will recognize."""
    WORK.mkdir(parents=True, exist_ok=True)
    source = Image.open(REFERENCE).convert("RGB")
    page = Image.new("RGB", (1920, 1080), PAPER)
    photo = source.resize((1156, 1080), Image.Resampling.LANCZOS)
    page.paste(photo, (1020, 0))
    d = ImageDraw.Draw(page)
    d.text((104, 110), "D E E P   S K Y    /    01", font=get_font(32, True), fill="#944829")
    d.line((104, 204, 908, 204), "#b9b4aa", 2)
    for i, title in enumerate(("Pillars of", "Creation")):
        d.text(
            (95, 285 + i * 158),
            title,
            font=ImageFont.truetype("georgia.ttf", 148),
            fill=INK,
            anchor="lt",
        )
    d.text((104, 683), "Stars form in the Eagle Nebula", font=get_font(54), fill=INK, anchor="lt")
    page.save(WORK / "smart.png")

    photo = source.resize((1920, 1796), Image.Resampling.LANCZOS)
    photo.crop((0, 466, 1920, 1546)).save(WORK / "lasso.png")
    contour = np.array(
        [
            (315, 342),
            (341, 319),
            (374, 307),
            (394, 277),
            (437, 253),
            (496, 229),
            (541, 218),
            (558, 223),
            (565, 238),
            (541, 289),
            (479, 319),
            (435, 365),
            (406, 393),
            (363, 419),
            (331, 414),
            (313, 392),
            (306, 364),
            (315, 342),
        ]
    )
    from scipy.interpolate import CubicSpline

    distance = np.r_[0, np.cumsum(np.linalg.norm(np.diff(contour, axis=0), axis=1))]
    curve = CubicSpline(distance, contour, bc_type="periodic")
    path = curve(np.linspace(0, distance[-1], 60)) * 3.2 - [0, 466]
    (WORK / "lasso.json").write_text(json.dumps(path.round().astype(int).tolist()))

    page = Image.new("RGB", (1920, 1080), "#c3dcff")
    d = ImageDraw.Draw(page)
    d.rounded_rectangle((460, 92, 1460, 995), 54, "white")
    logo = still_logo().resize((86, 86), Image.Resampling.LANCZOS)
    page.paste(logo, (625, 167), logo)
    d.text((753, 205), "Screen to Search", font=get_font(66, True), fill=INK, anchor="lm")
    page.paste(render_qr_image(PAYLOAD, module_px=13, quiet=4), (720, 298))
    d.text((960, 857), "View the project on GitHub", font=get_font(48), fill="#395677", anchor="mm")
    page.save(WORK / "qr.png")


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

    def rbox(
        x: int,
        y: int,
        w: int,
        h: int,
        rad: int,
        fill: tuple[int, int, int],
        border: tuple[int, int, int],
    ) -> None:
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
    left_vcentered(
        d,
        (98 * S, 359 * S, 318 * S, 377 * S),
        "Keep the app ready in the tray",
        f_small,
        (146, 157, 173),
    )

    # --- Right Card: Text and search ---
    left_vcentered(d, (373 * S, 78 * S, 633 * S, 106 * S), "Text and search", f_section, (242, 246, 252))
    left_vcentered(d, (373 * S, 126 * S, 633 * S, 146 * S), "Read text with", f_label, (198, 210, 226))
    left_vcentered(
        d,
        (373 * S, 150 * S, 648 * S, 170 * S),
        "Automatic multilingual OCR (PP-OCRv6)",
        f_small,
        (146, 157, 173),
    )

    def draw_dropdown(x: int, y: int, w: int, h: int, value: str) -> None:
        rbox(x, y, w, h, 9, (27, 34, 44), (53, 65, 81))
        d.line(
            ((x + w - 35) * S, (y + 8) * S, (x + w - 35) * S, (y + h - 8) * S),
            fill=(48, 59, 73),
            width=S,
        )
        cx_d = (x + w - 18) * S
        cy_d = (y + h // 2) * S
        d.line(
            [(cx_d - 4 * S, cy_d - 2 * S), (cx_d, cy_d + 2 * S), (cx_d + 4 * S, cy_d - 2 * S)],
            fill=(168, 182, 201),
            width=2 * S,
        )
        left_vcentered(
            d, ((x + 12) * S, y * S, (x + w - 40) * S, (y + h) * S), value, f_body, (242, 246, 252)
        )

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


# The UI pixels below come exclusively from SurfaceState::paint.
@lru_cache(maxsize=8)
def still(name):
    with Image.open(WORK / (name + ".png")) as source:
        return source.convert("RGB")


@lru_cache(None)
def data(name):
    return json.loads((WORK / (name + ".json")).read_text())


def shot(scene, t):
    start, end, button = data(scene + "-targets")
    lasso = scene == "lasso"
    qr = scene == "qr"
    p = tween(t, 1.5, 3.1 if lasso else 2.45)
    selected = 61 if lasso else 2
    if t < 0.72 or t >= 4.85:
        return still(scene), None
    if t < 1.5:
        index = 0
        point = lerp_point((970, 565), start, tween(t, 0.74, 1.43))
    elif lasso and p < 1:
        step = round(59 * p)
        index = step + 1
        point = data("lasso")[step]
    else:
        index = selected if qr or p >= 0.5 else 1
        point = lerp_point(start, end, p)
        point = lerp_point(point, button, tween(t, 3.29 if lasso else 3, 4.15))
        if t >= 4.08:
            index = selected + 1
        if t >= 4.65:
            index = selected + 2
    return still(f"{scene}-{index}"), point


def cursor(image, point, t):
    if point is None:
        return
    sprite = Image.new("RGBA", (400, 400))
    d = ImageDraw.Draw(sprite)
    age = t - (4.65 if t >= 4.65 else 1.5)
    if 0 <= age < 0.3:
        r = round(42 + 140 * age / 0.3)
        d.ellipse(
            (192 - r, 192 - r, 192 + r, 192 + r),
            outline=(122, 215, 255, round(255 * (1 - age / 0.3))),
            width=12,
        )
    outline = [
        (192, 192),
        (192, 344),
        (233, 306),
        (266, 373),
        (302, 355),
        (265, 288),
        (327, 288),
        (192, 192),
    ]
    d.polygon(outline, "white")
    d.line(outline, INK, 13, joint="curve")
    sprite = sprite.resize((128, 128), Image.Resampling.LANCZOS)
    image.paste(sprite, (round(point[0]) - 61, round(point[1]) - 61), sprite)


CAPTIONS = {
    "smart": ("Caps Lock", "Copy text from an image", "Eagle Nebula"),
    "lasso": ("L", "Trace a freehand cutout", "Image copied"),
    "qr": ("Q", "Read a QR code", "Link copied"),
}


@lru_cache(None)
def backdrop():
    # Soft pools of brand color behind the title and footage.
    y, x = np.mgrid[0:1080, 0:1920]
    base = np.zeros((1080, 1920, 3)) + [9, 16, 30]
    for cx, cy, color in [(240, -210, [22, 54, 103]), (1780, 1150, [7, 54, 60])]:
        base += np.exp(-((x - cx) ** 2 + (y - cy) ** 2) / 520000)[:, :, None] * color
    return Image.fromarray(base.astype(np.uint8))


def title(t, closing):
    page = backdrop().copy()
    d = ImageDraw.Draw(page)
    # Concentric rings expand from the center of the brand mark.
    for delay in (0, 0.32, 0.64):
        p = clamp((t - delay) / 1.8)
        r = int(110 + 950 * p)
        color = tuple(
            int(v + gain * math.sin(math.pi * p)) for v, gain in zip((13, 24, 42), (13, 28, 48))
        )
        d.ellipse((960 - r, 345 - r, 960 + r, 345 + r), outline=color, width=2)
    p = 1 - (1 - clamp(t / 0.57)) ** 4
    size = max(2, round(224 * p))
    logo = still_logo().resize((size, size), Image.Resampling.LANCZOS)
    page.paste(logo, (960 - size // 2, 345 - size // 2), logo)
    for i, (text, size, y) in enumerate(
        [
            ("Screen to Search", 126, 584),
            (
                "Windows   /   macOS   /   Linux" if closing else "Copy text, images and QR links",
                52,
                735,
            ),
        ]
    ):
        reveal = tween(t, 0.07 + i * 0.12, 0.55 + i * 0.12)
        color = tuple(round(a * reveal) for a in ((241, 247, 255) if i == 0 else (129, 218, 221)))
        d.text(
            (960, y + round(45 * (1 - reveal))),
            text,
            anchor="mm",
            font=get_font(size, i == 0),
            fill=color,
        )
    return page


@lru_cache(None)
def still_logo():
    return Image.open(LOGO_PATH).convert("RGBA")


def camera(frame, point, scene, amount, size):
    # Keep the selected object and its action panel in view throughout the push-in.
    zoom = 1 + amount * {"smart": 0.28, "lasso": 0.22, "qr": 0.20}[scene]
    x = (1920 - 1920 / zoom) * {"smart": 0.075, "lasso": 1, "qr": 0.5}[scene]
    y = (1080 - 1080 / zoom) * {"smart": 1, "lasso": 0.93, "qr": 0.72}[scene]
    scale = size[0] / 1920 * zoom
    matrix = np.float32([[scale, 0, -x * scale], [0, scale, -y * scale]])
    image = cv2.warpAffine(
        np.asarray(frame), matrix, size, flags=cv2.INTER_CUBIC, borderMode=cv2.BORDER_REPLICATE
    )
    pos = None if point is None else ((point[0] - x) * scale, (point[1] - y) * scale)
    return Image.fromarray(image), pos


def chapter(scene, t, inline=False):
    frame, point = shot(scene, t)
    key, caption, result = CAPTIONS[scene]
    if t < 0.72:
        key = "Hold Caps Lock"
    elif scene == "smart":
        key = "Smart"
    if t >= 4.85:
        key, caption = (
            "Copied",
            result if scene == "smart" else ("Image cutout" if scene == "lasso" else "GitHub link"),
        )
    if inline:
        # Fixed framing keeps the animated README images compact.
        page, point = camera(frame, point, scene, 1, (960, 540))
        cursor(page, point, t)
        return page
    page = backdrop().copy()
    d = ImageDraw.Draw(page)
    reveal = tween(t, 0, 0.42)
    shift = round((1 - reveal) * 58)
    x = 86 + shift
    d.text(
        (x, 92),
        f"0{SCENES.index(scene) + 1}   /   03",
        font=get_font(32, True),
        fill="#7fdcd6",
        anchor="lm",
    )
    d.text((x + 188, 88), caption, font=get_font(56, True), fill="white", anchor="lm")
    kw = round(get_font(38, True).getlength(key)) + 94
    box = (1834 - kw, 52, 1834, 130)
    d.rounded_rectangle(box, 18, "#92e7d3" if t >= 4.85 else "#c0dbff")
    centered(d, box, key, get_font(38, True), INK)
    amount = tween(t, 0.66, 1.98) * (1 - tween(t, 4.82, 5.65))
    size = (1536, 864)
    crop, pos = camera(frame, point, scene, amount, size)
    cursor(crop, pos, t)
    page.paste(crop, (192, 168 + shift), round_mask())
    return page


@lru_cache(None)
def round_mask():
    mask = Image.new("L", (1536, 864))
    ImageDraw.Draw(mask).rounded_rectangle((0, 0, 1535, 863), 32, 255)
    return mask


def movie_frame(t):
    if t < 2:
        return title(t, False)
    if t >= 20:
        return title(t - 20, True)
    return chapter(SCENES[int((t - 2) // 6)], (t - 2) % 6)


def cover():
    page = backdrop().copy()
    d = ImageDraw.Draw(page)
    logo = still_logo().resize((144, 144), Image.Resampling.LANCZOS)
    page.paste(logo, (102, 132), logo)
    d.text((100, 338), "Screen to", font=get_font(144, True), anchor="lt", fill="white")
    d.text((100, 510), "Search", font=get_font(144, True), anchor="lt", fill="#8abeff")
    d.rounded_rectangle((106, 790, 728, 914), 62, "#b4f3e6")
    d.polygon([(166, 828), (166, 876), (205, 852)], INK)
    d.text((242, 849), "Watch demo   /   0:22", font=get_font(43, True), anchor="lm", fill=INK)
    photo = still("lasso-62").crop((830, 0, 1920, 1080)).resize((1008, 996), Image.Resampling.LANCZOS)
    mask = Image.new("L", photo.size)
    ImageDraw.Draw(mask).rounded_rectangle((0, 0, 1007, 995), 48, 255)
    page.paste(photo, (870, 42), mask)
    page.save(MEDIA / "walkthrough-cover.webp", quality=95)


def score():
    """Original 120 bpm electric piano bed with synchronized key and mouse cues."""
    from scipy.io.wavfile import write

    rate = 48000
    audio = np.zeros((22 * rate, 2))
    rng = np.random.default_rng(42)

    def add(at, samples, pan=0):
        start = round(at * rate)
        chunk = audio[start : start + len(samples)]
        chunk += samples[: len(chunk), None] * np.array([1 - pan, 1 + pan])

    def note(at, midi, level, decay, pan=0):
        time = np.arange(round(rate * decay * 4)) / rate
        phase = time * 2 * np.pi * 440 * 2 ** ((midi - 69) / 12)
        tone = np.sin(phase + 0.38 * np.sin(2 * phase) * np.exp(-6 * time)) + 0.19 * np.sin(
            phase * 1.003
        )
        add(at, level * tone * np.exp(-time / decay) * (1 - np.exp(-time * 130)), pan)

    chords = [(38, 57, 61, 64, 66), (35, 54, 57, 61, 64), (31, 54, 57, 59, 62), (33, 52, 57, 59, 61)]
    for bar in range(11):
        bass, *chord = chords[bar % 4 if bar < 10 else 0]
        at = 2 * bar
        note(at, bass, 0.13, 1.1)
        for i, n in enumerate(chord):
            note(at + i * 0.028, n, 0.052, 0.84, (i - 1.5) * 0.24)
        if bar < 10:
            for i, beat in enumerate((0.5, 0.875, 1.5)):
                note(at + beat, chord[(bar + i) % 4] + 12, 0.045, 0.23, 0.3 * (-1) ** i)
    for offset in (2, 8, 14):
        for beat in (0.72, 1.5, 4.65):
            time = np.arange(3600) / rate
            add(
                offset + beat,
                (0.14 * rng.normal(size=len(time)) + 0.16 * np.sin(time * 6200)) * np.exp(-time * 190),
            )
        note(offset + 4.84, 78, 0.08, 0.18)
        note(offset + 4.96, 81, 0.06, 0.22)
    audio[-rate:] *= np.linspace(1, 0, rate)[:, None]
    write(WORK / "score.wav", rate, (audio / np.max(abs(audio)) * 25000).astype(np.int16))


def encode(output, frames, fps, size, video=False):
    cmd = [
        "ffmpeg",
        "-y",
        "-loglevel",
        "error",
        "-f",
        "rawvideo",
        "-pix_fmt",
        "rgb24",
        "-s",
        size,
        "-r",
        str(fps),
        "-i",
        "-",
    ]
    if video:
        cmd += [
            "-i",
            str(WORK / "score.wav"),
            "-c:v",
            "libx264",
            "-preset",
            "fast",
            "-crf",
            "15",
            "-pix_fmt",
            "yuv420p",
            "-movflags",
            "+faststart",
            "-c:a",
            "aac",
            "-b:a",
            "192k",
        ]
    else:
        cmd += ["-c:v", "libwebp_anim", "-lossless", "1", "-compression_level", "2", "-loop", "0"]
    with subprocess.Popen(cmd + [str(output)], stdin=subprocess.PIPE) as proc:
        for frame in frames:
            proc.stdin.write(frame.tobytes())
    if proc.returncode:
        raise RuntimeError(f"Encoding failed for {output}")
    print(output.name, output.stat().st_size)


def preview():
    sheet = Image.new("RGB", (1440, 1080))
    for index, t in enumerate((1, 2.5, 4.5, 6.45, 9, 10.6, 12.5, 14.5, 16.5, 18.5, 19.5, 21)):
        frame = movie_frame(t)
        frame.thumbnail((480, 270), Image.Resampling.LANCZOS)
        sheet.paste(frame, (index % 3 * 480, index // 3 * 270))
    sheet.save(WORK / "preview.png")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--reuse", action="store_true", help="reuse existing native frames")
    parser.add_argument("--only", choices=("video", "preview", "settings", "cover", *SCENES))
    args = parser.parse_args()
    if args.only in (None, "settings"):
        render_settings_preview()
        if args.only:
            return
    if not args.reuse:
        prepare()
        subprocess.run(
            ["cargo", "test", "--release", "-p", "sts-win", "capture_native_demo", "--", "--ignored"],
            cwd=ROOT / "rust",
            env={**os.environ, "STS_DEMO_DIR": str(WORK)},
            check=True,
        )
    if args.only == "preview":
        preview()
        return
    if args.only in (None, "video"):
        score()
        encode(VIDEO_PATH, (movie_frame(i / FPS) for i in range(22 * FPS)), FPS, "1920x1080", True)
    for scene, stem in zip(SCENES, ("demo-smart-text", "demo-lasso-image", "demo-qr-code")):
        if args.only in (None, scene):
            encode(
                MEDIA / (stem + ".webp"),
                (chapter(scene, i / 24, True) for i in range(144)),
                24,
                "960x540",
            )
    if args.only in (None, "cover"):
        cover()


if __name__ == "__main__":
    main()
