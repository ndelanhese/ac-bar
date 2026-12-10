#!/usr/bin/env python3
"""Generate the app icon: assets/AppIcon.icns (and assets/AppIcon.iconset/*.png).

Standard library only, plus the macOS tools `sips` (resize) and `iconutil` (pack .icns).
Draws a macOS-style squircle (superellipse, n = 5, on the 1024 px grid with the usual 100 px
margin) filled with a cool blue gradient, a soft top highlight, and the same snowflake as the
tray glyph (tools/gen_tray_icon.py: 6 arms with a chevron near each tip) in white with a subtle
drop shadow. Anti-aliasing is analytic (signed distance), so one 1024 px render is exact and the
smaller sizes are downscaled from it. Run from the repo root (takes ~30 s):
    python3 tools/gen_app_icon.py
"""
import math
import shutil
import subprocess
import sys
from pathlib import Path

sys.dont_write_bytecode = True  # no __pycache__ in tools/
sys.path.insert(0, str(Path(__file__).parent))
from gen_tray_icon import VIEW, dist, png, segments  # noqa: E402  (same glyph geometry)

SIZE = 1024
MARGIN = 100  # Apple's macOS icon grid: 824 px body inside 1024
HALF = (SIZE - 2 * MARGIN) / 2
N = 5.0  # superellipse exponent (close to the macOS continuous-corner squircle)
GLYPH = 580  # snowflake box, px
STROKE = 1.65  # grid units (24-unit grid), a touch lighter than the tray glyph at this size

TOP = (0.40, 0.74, 1.00)  # light sky blue
BOTTOM = (0.05, 0.36, 0.86)  # deep cool blue


def squircle_sd(x, y):
    """Approximate signed distance (px) to the superellipse edge; negative inside."""
    nx, ny = abs(x - SIZE / 2) / HALF, abs(y - SIZE / 2) / HALF
    r = (nx ** N + ny ** N) ** (1 / N)
    return (r - 1) * HALF


def lerp(a, b, t):
    return a + (b - a) * t


def render():
    segs = segments()
    g_scale = VIEW / GLYPH  # grid units per pixel
    g_off = (SIZE - GLYPH) / 2
    rows = []
    for y in range(SIZE):
        row = bytearray([0])
        for x in range(SIZE):
            px, py = x + 0.5, y + 0.5
            body = max(0.0, min(1.0, 0.5 - squircle_sd(px, py)))
            if body == 0.0:
                # outside: a soft contact shadow under the body
                sd = squircle_sd(px, py - 12)
                a = max(0.0, 1 - sd / 28) * 0.22 if sd < 28 else 0.0
                row += bytes([0, 0, 0, round(a * 255)])
                continue
            t = (py - MARGIN) / (SIZE - 2 * MARGIN)
            r, g, b = (lerp(TOP[i], BOTTOM[i], t) for i in range(3))
            # top highlight: a gentle radial glow near the top edge
            glow = max(0.0, 1 - math.hypot((px - SIZE / 2) / 520, (py - MARGIN) / 300)) * 0.18
            r, g, b = (min(1.0, c + glow) for c in (r, g, b))
            gx, gy = (px - g_off) * g_scale, (py - g_off) * g_scale
            d = min(dist(gx, gy, *s) for s in segs) - STROKE / 2
            ink = max(0.0, min(1.0, 0.5 - d / g_scale))
            # shadow: same glyph offset down, blurred by distance
            gsx, gsy = gx, gy - 10 * g_scale
            ds = min(dist(gsx, gsy, *s) for s in segs) - STROKE / 2
            shadow = max(0.0, 1 - ds / (18 * g_scale)) * 0.25 if ds < 18 * g_scale else 0.0
            r, g, b = (c * (1 - shadow) for c in (r, g, b))
            r, g, b = (lerp(c, 1.0, ink) for c in (r, g, b))
            row += bytes([round(r * 255), round(g * 255), round(b * 255), round(body * 255)])
        rows.append(bytes(row))
    return b"".join(rows)


if __name__ == "__main__":
    assets = Path("assets")
    iconset = assets / "AppIcon.iconset"
    shutil.rmtree(iconset, ignore_errors=True)
    iconset.mkdir(parents=True)
    master = iconset / "icon_512x512@2x.png"
    master.write_bytes(png(SIZE, render()))
    for pt in (16, 32, 128, 256, 512):
        for scale in (1, 2):
            px = pt * scale
            name = f"icon_{pt}x{pt}{'@2x' if scale == 2 else ''}.png"
            if px == SIZE:
                continue
            subprocess.run(["sips", "-z", str(px), str(px), str(master), "--out", str(iconset / name)],
                           check=True, stdout=subprocess.DEVNULL)
    subprocess.run(["iconutil", "-c", "icns", str(iconset), "-o", str(assets / "AppIcon.icns")], check=True)
    print(assets / "AppIcon.icns")
