#!/usr/bin/env python3
"""Generate the menu bar template icon (assets/tray-icon.png 18 px, assets/tray-icon@2x.png 36 px).

Standard library only. Draws a snowflake (3 strokes through the center, a chevron at each
end) in black with an anti-aliased alpha channel; macOS only uses the alpha of a template
image and recolors it for light/dark menu bars. Run from the repo root:
    python3 tools/gen_tray_icon.py
"""
import math
import struct
import zlib
from pathlib import Path

VIEW = 24.0  # design grid, same as the UI icon set
STROKE = 2.0  # in grid units; a little heavier than the UI (1.75) to read at 18 px


def segments():
    c = VIEW / 2
    arm = 9.5
    tip = 3.2  # chevron size
    segs = []
    for k in range(6):
        a = math.radians(90 + 60 * k)
        dx, dy = math.cos(a), -math.sin(a)
        ex, ey = c + dx * arm, c + dy * arm
        segs.append((c, c, ex, ey))
        # chevron a bit inside the tip, opening outward
        bx, by = c + dx * (arm - 3.4), c + dy * (arm - 3.4)
        for s in (-1, 1):
            b = a + s * math.radians(50)
            segs.append((bx, by, bx + math.cos(b) * tip, by - math.sin(b) * tip))
    return segs


def dist(px, py, x1, y1, x2, y2):
    vx, vy = x2 - x1, y2 - y1
    t = max(0.0, min(1.0, ((px - x1) * vx + (py - y1) * vy) / (vx * vx + vy * vy)))
    return math.hypot(px - (x1 + t * vx), py - (y1 + t * vy))


def render(size):
    segs = segments()
    scale = VIEW / size  # grid units per pixel
    rows = []
    for y in range(size):
        row = bytearray([0])  # filter type: none
        for x in range(size):
            px, py = (x + 0.5) * scale, (y + 0.5) * scale
            d = min(dist(px, py, *s) for s in segs) - STROKE / 2  # round caps
            # coverage over one pixel width, in grid units
            a = max(0.0, min(1.0, 0.5 - d / scale))
            row += bytes([0, 0, 0, round(a * 255)])
        rows.append(bytes(row))
    return b"".join(rows)


def png(size, raw):
    def chunk(kind, data):
        body = kind + data
        return struct.pack(">I", len(data)) + body + struct.pack(">I", zlib.crc32(body) & 0xFFFFFFFF)

    ihdr = struct.pack(">IIBBBBB", size, size, 8, 6, 0, 0, 0)  # 8-bit RGBA
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", ihdr) + chunk(b"IDAT", zlib.compress(raw, 9)) + chunk(b"IEND", b"")


if __name__ == "__main__":
    out = Path("assets")
    out.mkdir(exist_ok=True)
    for name, size in (("tray-icon.png", 18), ("tray-icon@2x.png", 36)):
        (out / name).write_bytes(png(size, render(size)))
        print(out / name)
