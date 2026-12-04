#!/usr/bin/env python3
"""Generate geometric Sluice brand SVGs and PNG/ICO/ICNS icons (pure Python stdlib, MIT)."""

import math
import struct
import zlib
from pathlib import Path


def rounded_gate_path(half_w: float, half_h: float, chamfer: float, stroke_w: float, color: str) -> str:
    """Build a closed octagonal gate contour path for Sluice."""
    c = min(chamfer, half_w * 0.45, half_h * 0.45)
    pts = [
        (-half_w + c, -half_h),
        (half_w - c, -half_h),
        (half_w, -half_h + c),
        (half_w, half_h - c),
        (half_w - c, half_h),
        (-half_w + c, half_h),
        (-half_w, half_h - c),
        (-half_w, -half_h + c),
    ]
    d = " ".join(f"{'M' if i == 0 else 'L'}{x:.2f},{y:.2f}" for i, (x, y) in enumerate(pts))
    return f'<path d="{d} Z" fill="none" stroke="{color}" stroke-width="{stroke_w:.2f}" stroke-linejoin="round"/>'


def app_mark_svg(color: str = "#000000") -> str:
    """Eleven concentric geometric Sluice gate paths (rim first) compatible with assets::mark_layers()."""
    paths = []
    for i in range(11):
        scale = 1.0 - i * 0.068
        w = 78.0 * scale
        h = 64.0 * scale
        chamfer = 24.0 * scale
        stroke_w = 1.2 + (2.6 if 2 <= i <= 5 else 0.7)
        paths.append(rounded_gate_path(w, h, chamfer, stroke_w, color))
    # Inner horizontal sluice flow channel bar + vertical weir gate bar
    paths.append(
        f'<path d="M-36.00,-6.00 L36.00,-6.00 L36.00,6.00 L-36.00,6.00 Z" fill="none" stroke="{color}" stroke-width="2.20" stroke-linejoin="round"/>'
    )
    paths.append(
        f'<path d="M-6.00,-28.00 L6.00,-28.00 L6.00,28.00 L-6.00,28.00 Z" fill="none" stroke="{color}" stroke-width="2.20" stroke-linejoin="round"/>'
    )
    return (
        '<svg xmlns="http://www.w3.org/2000/svg" viewBox="-84 -84 168 168">'
        '<g transform="scale(0.8853)">'
        + "".join(paths)
        + "</g></svg>\n"
    )


def app_icon_svg() -> str:
    inner = app_mark_svg("#E8F1F8").strip()
    g_start = inner.index('<g transform="scale(0.8853)">')
    g_block = inner[g_start:-len("</svg>")]
    return (
        '<svg xmlns="http://www.w3.org/2000/svg" viewBox="-110 -110 220 220">'
        '<defs><linearGradient id="bg" x1="0" y1="-110" x2="0" y2="110" gradientUnits="userSpaceOnUse">'
        '<stop offset="0" stop-color="#1A222D"/><stop offset="1" stop-color="#0A0E14"/>'
        '</linearGradient></defs>'
        '<rect x="-110" y="-110" width="220" height="220" rx="49" fill="url(#bg)"/>'
        f"{g_block}</svg>\n"
    )


def wordmark_svg() -> str:
    """Clean geometric vector wordmark for SLUICE (571.26 x 100 viewBox)."""
    # Crisp 6-letter geometric stroke glyphs in a balanced 571.26 x 100 frame.
    glyphs = [
        # S
        "M68,20 L22,20 C12,20 8,25 8,34 C8,43 13,47 24,49 L52,53 C64,55 70,61 70,71 C70,82 61,88 46,88 L8,88",
        # L
        "M106,18 L106,88 L164,88",
        # U
        "M194,18 L194,68 C194,81 203,88 220,88 C237,88 246,81 246,68 L246,18",
        # I
        "M290,18 L290,88",
        # C
        "M388,24 C381,19 372,17 360,17 C338,17 324,31 324,53 C324,75 338,89 360,89 C372,89 381,86 388,81",
        # E
        "M422,88 L422,18 L480,18 M422,52 L470,52 M422,88 L480,88",
    ]
    paths = "".join(
        f'<path d="{d}" fill="none" stroke="currentColor" stroke-width="8" stroke-linecap="round" stroke-linejoin="round"/>'
        for d in glyphs
    )
    return (
        '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 500 106">'
        + paths
        + "</svg>\n"
    )


def mark_svg() -> str:
    """Monochrome geometric Sluice emblem for model/provider list rows."""
    return (
        '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none">'
        '<rect x="3" y="4" width="18" height="16" rx="4" stroke="currentColor" stroke-width="1.8"/>'
        '<path d="M7.5 12H16.5M12 7.5V16.5" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"/>'
        "</svg>\n"
    )


def coverage(d: float) -> float:
    return min(1.0, max(0.0, 0.5 - d))


def rounded_rect_sdf(x: float, y: float, cx: float, cy: float, hw: float, hh: float, r: float) -> float:
    qx = abs(x - cx) - (hw - r)
    qy = abs(y - cy) - (hh - r)
    return math.hypot(max(qx, 0.0), max(qy, 0.0)) + min(max(qx, qy), 0.0) - r


def box_stroke_cov(x: float, y: float, cx: float, cy: float, hw: float, hh: float, r: float, half_t: float) -> float:
    d = abs(rounded_rect_sdf(x, y, cx, cy, hw, hh, r)) - half_t
    return coverage(d)


def seg_cov(x: float, y: float, x1: float, y1: float, x2: float, y2: float, half_t: float) -> float:
    dx, dy = x2 - x1, y2 - y1
    l2 = dx * dx + dy * dy
    t = 0.0 if l2 == 0 else max(0.0, min(1.0, ((x - x1) * dx + (y - y1) * dy) / l2))
    dist = math.hypot(x - (x1 + t * dx), y - (y1 + t * dy)) - half_t
    return coverage(dist)


def encode_png(size: int, rgba: bytes) -> bytes:
    rows = bytearray()
    stride = size * 4
    for y in range(size):
        rows.append(0)
        rows.extend(rgba[y * stride : (y + 1) * stride])

    def chunk(kind: bytes, data: bytes) -> bytes:
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))

    ihdr = struct.pack(">IIBBBBB", size, size, 8, 6, 0, 0, 0)
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", ihdr) + chunk(b"IDAT", zlib.compress(bytes(rows), 9)) + chunk(b"IEND", b"")


def render_app_png(size: int) -> bytes:
    cx = size / 2.0
    cy = size / 2.0
    s = size / 256.0
    out = bytearray(size * size * 4)
    idx = 0
    for j in range(size):
        y = j + 0.5
        t_grad = j / max(1, size - 1)
        bg_r = round(26 + (10 - 26) * t_grad)
        bg_g = round(34 + (14 - 34) * t_grad)
        bg_b = round(45 + (20 - 45) * t_grad)
        for i in range(size):
            x = i + 0.5
            tile_alpha = coverage(rounded_rect_sdf(x, y, cx, cy, 128.0 * s, 128.0 * s, 54.0 * s))
            if tile_alpha <= 0.0:
                idx += 4
                continue
            mark_cov = max(
                box_stroke_cov(x, y, cx, cy, 74.0 * s, 60.0 * s, 20.0 * s, 7.5 * s),
                box_stroke_cov(x, y, cx, cy, 48.0 * s, 38.0 * s, 12.0 * s, 5.0 * s),
                seg_cov(x, y, cx - 32.0 * s, cy, cx + 32.0 * s, cy, 5.0 * s),
                seg_cov(x, y, cx, cy - 26.0 * s, cx, cy + 26.0 * s, 5.0 * s),
            )
            r = round(bg_r + (232 - bg_r) * mark_cov)
            g = round(bg_g + (244 - bg_g) * mark_cov)
            b = round(bg_b + (252 - bg_b) * mark_cov)
            a = round(tile_alpha * 255)
            out[idx] = r
            out[idx + 1] = g
            out[idx + 2] = b
            out[idx + 3] = a
            idx += 4
    return encode_png(size, bytes(out))


def render_tray_png(size: int = 32) -> bytes:
    cx = size / 2.0
    cy = size / 2.0
    s = size / 32.0
    out = bytearray(size * size * 4)
    idx = 0
    for j in range(size):
        y = j + 0.5
        for i in range(size):
            x = i + 0.5
            cov = max(
                box_stroke_cov(x, y, cx, cy, 11.0 * s, 9.5 * s, 3.0 * s, 1.35 * s),
                seg_cov(x, y, cx - 5.5 * s, cy, cx + 5.5 * s, cy, 1.2 * s),
                seg_cov(x, y, cx, cy - 4.5 * s, cx, cy + 4.5 * s, 1.2 * s),
            )
            alpha = round(cov * 255)
            out[idx] = 240
            out[idx + 1] = 244
            out[idx + 2] = 248
            out[idx + 3] = alpha
            idx += 4
    return encode_png(size, bytes(out))


def encode_ico(image_256: bytes) -> bytes:
    return struct.pack("<HHH", 0, 1, 1) + struct.pack("<BBBBHHII", 0, 0, 0, 0, 1, 32, len(image_256), 22) + image_256


def encode_icns(image_256: bytes, image_128: bytes) -> bytes:
    entries = (
        b"ic07" + struct.pack(">I", 8 + len(image_128)) + image_128
        + b"ic08" + struct.pack(">I", 8 + len(image_256)) + image_256
    )
    return b"icns" + struct.pack(">I", 8 + len(entries)) + entries


def main() -> None:
    brand_dir = Path(__file__).resolve().parent
    assets_dir = brand_dir.parent
    icons_dir = assets_dir / "icons"
    marks_dir = assets_dir / "marks"

    (brand_dir / "app-mark.svg").write_bytes(app_mark_svg("#000000").encode("utf-8"))
    (brand_dir / "app-icon.svg").write_bytes(app_icon_svg().encode("utf-8"))
    (brand_dir / "nexus-wordmark.svg").write_bytes(wordmark_svg().encode("utf-8"))
    (marks_dir / "nexus.svg").write_bytes(mark_svg().encode("utf-8"))

    png_32 = render_app_png(32)
    png_128 = render_app_png(128)
    png_256 = render_app_png(256)
    (icons_dir / "32x32.png").write_bytes(png_32)
    (icons_dir / "128x128@2x.png").write_bytes(png_256)
    (icons_dir / "icon.ico").write_bytes(encode_ico(png_256))
    (icons_dir / "icon.icns").write_bytes(encode_icns(png_256, png_128))
    (icons_dir / "tray.png").write_bytes(render_tray_png(32))


if __name__ == "__main__":
    main()
