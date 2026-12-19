"""Local barcode/QR decoding, structured payload parsing, and OCR entity detection for Linux."""

from dataclasses import dataclass
import re
from urllib.parse import quote, urlsplit

_KNOWN_TLDS = {
    "com", "org", "net", "edu", "gov", "io", "dev", "app", "ai", "co", "me", "tv",
    "uk", "de", "fr", "jp", "ca", "au", "us", "eu", "nl", "es", "it", "br", "in",
    "kr", "cn", "gg", "xyz", "info", "tech", "cloud", "wiki", "rs", "sh", "to", "ly",
}
_HEX_RE = re.compile(r"(?<![A-Za-z0-9])#([0-9A-Fa-f]{6}|[0-9A-Fa-f]{8}|[0-9A-Fa-f]{3})(?![A-Za-z0-9])")
_RGB_RE = re.compile(r"rgba?\(\s*(\d{1,3})\s*,\s*(\d{1,3})\s*,\s*(\d{1,3})", re.IGNORECASE)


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


def detect_entities(text):
    """Detect actionable URL, email, and CSS/hex color inside OCR text."""
    result = {"url": None, "email": None, "color": None}
    trimmed = (text or "").strip()
    if not trimmed:
        return result

    edges = "\"'`()[]{}<>,;!?"
    for raw in trimmed.split():
        tok = raw.strip(edges).rstrip(".")
        if not tok:
            continue
        if result["email"] is None:
            cand = tok[7:] if tok.lower().startswith("mailto:") else tok
            cand = cand.split("?", 1)[0]
            if "@" in cand:
                local, _, domain = cand.partition("@")
                if local and "." in domain and not domain.startswith(".") and not domain.endswith(".") and "@" not in domain:
                    result["email"] = cand
        if result["url"] is None and "@" not in tok:
            low = tok.lower()
            if low.startswith(("https://", "http://")):
                if web_link(tok):
                    result["url"] = tok
            elif "." in tok:
                host = re.split(r"[/?#]", tok, maxsplit=1)[0]
                labels = host.split(".")
                if len(labels) >= 2 and all(labels) and (labels[0].lower() == "www" or labels[-1].lower() in _KNOWN_TLDS):
                    result["url"] = "https://" + tok

    m_hex = _HEX_RE.search(trimmed)
    if m_hex:
        d = m_hex.group(1)
        if len(d) >= 6:
            r, g, b = int(d[0:2], 16), int(d[2:4], 16), int(d[4:6], 16)
            result["color"] = (r, g, b, f"#{r:02X}{g:02X}{b:02X}", f"rgb({r}, {g}, {b})")
        elif len(d) == 3:
            r, g, b = int(d[0], 16) * 17, int(d[1], 16) * 17, int(d[2], 16) * 17
            result["color"] = (r, g, b, f"#{r:02X}{g:02X}{b:02X}", f"rgb({r}, {g}, {b})")
    else:
        m_rgb = _RGB_RE.search(trimmed)
        if m_rgb:
            r, g, b = int(m_rgb.group(1)), int(m_rgb.group(2)), int(m_rgb.group(3))
            if r <= 255 and g <= 255 and b <= 255:
                result["color"] = (r, g, b, f"#{r:02X}{g:02X}{b:02X}", f"rgb({r}, {g}, {b})")
    return result


def parse_code_payload(text, fmt="QR Code"):
    """Parse structured QR/barcode payloads (Wi-Fi, vCard, mailto, geo, otpauth, URL)."""
    trimmed = (text or "").strip()
    url = web_link(trimmed)
    if url:
        return {"kind": "url", "badge": f"{fmt} · Link", "preview": url, "open_url": url, "open_label": "Open link"}

    if trimmed.upper().startswith("WIFI:"):
        body = trimmed[5:]
        ssid = password = auth = ""
        for field in re.split(r"(?<!\\);", body):
            if ":" in field:
                k, v = field.split(":", 1)
                v = v.replace(r"\;", ";").replace(r"\:", ":").replace(r"\\", "\\")
                ku = k.upper()
                if ku == "S":
                    ssid = v
                elif ku == "P":
                    password = v
                elif ku == "T":
                    auth = v
        if ssid:
            parts = [f"Network: {ssid}"]
            if auth and auth.lower() != "nopass":
                parts.append(f"Security: {auth}")
            if password:
                parts.append(f"Password: {password}")
            return {
                "kind": "wifi",
                "badge": f"{fmt} · Wi-Fi",
                "preview": "  •  ".join(parts),
                "ssid": ssid,
                "password": password,
            }

    if trimmed.upper().startswith("BEGIN:VCARD"):
        name = email = phone = ""
        for line in trimmed.splitlines():
            if ":" not in line:
                continue
            k_raw, val = line.split(":", 1)
            k = k_raw.split(";", 1)[0].upper()
            val = val.strip()
            if not val:
                continue
            if k == "FN":
                name = val
            elif k == "EMAIL" and not email:
                email = val
            elif k == "TEL" and not phone:
                phone = val
        if name or email or phone:
            preview = "  •  ".join(p for p in (name, email, phone) if p)
            out = {"kind": "vcard", "badge": f"{fmt} · Contact", "preview": preview}
            if email:
                out["open_url"] = f"mailto:{email}"
                out["open_label"] = "Send email"
            return out

    if trimmed.lower().startswith("mailto:"):
        addr = trimmed[7:].split("?", 1)[0].strip()
        if "@" in addr:
            return {"kind": "email", "badge": f"{fmt} · Email", "preview": addr, "open_url": trimmed, "open_label": "Send email"}

    if trimmed.lower().startswith("geo:"):
        coords = re.split(r"[?;]", trimmed[4:], maxsplit=1)[0]
        parts = [p.strip() for p in coords.split(",")]
        if len(parts) >= 2:
            try:
                float(parts[0])
                float(parts[1])
                maps_url = f"https://www.google.com/maps/search/?api=1&query={quote(parts[0] + ',' + parts[1])}"
                return {"kind": "geo", "badge": f"{fmt} · Location", "preview": f"Coordinates: {parts[0]}, {parts[1]}", "open_url": maps_url, "open_label": "Open map"}
            except ValueError:
                pass

    return {"kind": "text", "badge": fmt, "preview": text}


@dataclass(frozen=True)
class QrCode:
    text: str
    bounds: tuple[int, int, int, int]
    format: str = "QR Code"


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
    try:
        formats = (
            zxingcpp.BarcodeFormat.QRCode
            | zxingcpp.BarcodeFormat.DataMatrix
            | zxingcpp.BarcodeFormat.Aztec
            | zxingcpp.BarcodeFormat.PDF417
            | zxingcpp.BarcodeFormat.EAN13
            | zxingcpp.BarcodeFormat.EAN8
            | zxingcpp.BarcodeFormat.UPCA
            | zxingcpp.BarcodeFormat.UPCE
            | zxingcpp.BarcodeFormat.Code128
            | zxingcpp.BarcodeFormat.Code39
            | zxingcpp.BarcodeFormat.Code93
        )
    except AttributeError:
        formats = zxingcpp.BarcodeFormat.QRCode
    results = zxingcpp.read_barcodes(view, formats=formats, text_mode=zxingcpp.TextMode.Plain)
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
        fmt_name = str(getattr(result, "format", "QR Code")).replace("BarcodeFormat.", "")
        if fmt_name == "QRCode":
            fmt_name = "QR Code"
        codes.append(QrCode(result.text, bounds, fmt_name))
    return sorted(codes, key=lambda code: (code.bounds[1], code.bounds[0]))
