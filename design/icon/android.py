# SPDX-License-Identifier: AGPL-3.0-or-later
"""Makes the Android launcher icons from the mark and the background.

An adaptive icon is two 108 dp layers, and the launcher masks them to its own shape: a circle, a
squircle (Samsung's One UI), a rounded square, or a teardrop. Only the middle 72 dp ever shows, and
only a 66 dp circle in the middle is sure to show under every mask. So the mark is placed by the
smallest circle around its pixels, and that circle is made 58 dp across: inside the safe zone under
every mask, with the margin the other icons on a home screen have.

Writes, for each density, `ic_launcher_foreground.png` (the mark), `ic_launcher_background.png`
(the gradient, full bleed), `ic_launcher_monochrome.png` (a glyph of the mark for themed icons: the
crystals as one shape, and the rock under them apart from it), and
the pre-Android 8 icons `ic_launcher.png` and `ic_launcher_round.png`. With `--preview DIR`, also
draws the icon under each mask, to look at.

    python3 design/icon/android.py [--preview DIR]

Needs Pillow and NumPy.
"""

import argparse
import math
import random
from pathlib import Path

import numpy as np
from PIL import Image, ImageDraw, ImageFilter

HERE = Path(__file__).resolve().parent
RES = HERE.parent.parent / "crates/drusite-app/gen/android/app/src/main/res"

CANVAS_DP = 108
VISIBLE_DP = 72
SAFE_DP = 66
MARK_DP = 58
LEGACY_DP = 48
DENSITIES = {"mdpi": 1, "hdpi": 1.5, "xhdpi": 2, "xxhdpi": 3, "xxxhdpi": 4}
OPAQUE = 24


def enclosing_circle(points):
    """The smallest circle around `points` (Welzl's algorithm, iterative): (x, y, r)."""
    pts = list(points)
    random.Random(7).shuffle(pts)

    def circle2(a, b):
        cx, cy = (a[0] + b[0]) / 2, (a[1] + b[1]) / 2
        return cx, cy, math.dist(a, (cx, cy))

    def circle3(a, b, c):
        ax, ay = a
        bx, by = b
        cx, cy = c
        d = 2 * (ax * (by - cy) + bx * (cy - ay) + cx * (ay - by))
        if abs(d) < 1e-12:
            return max((circle2(p, q) for p, q in ((a, b), (a, c), (b, c))), key=lambda t: t[2])
        ux = ((ax**2 + ay**2) * (by - cy) + (bx**2 + by**2) * (cy - ay) + (cx**2 + cy**2) * (ay - by)) / d
        uy = ((ax**2 + ay**2) * (cx - bx) + (bx**2 + by**2) * (ax - cx) + (cx**2 + cy**2) * (bx - ax)) / d
        return ux, uy, math.dist(a, (ux, uy))

    def inside(c, p):
        return math.dist((c[0], c[1]), p) <= c[2] + 1e-7

    c = None
    for i, p in enumerate(pts):
        if c is not None and inside(c, p):
            continue
        c = (p[0], p[1], 0.0)
        for j in range(i):
            q = pts[j]
            if inside(c, q):
                continue
            c = circle2(p, q)
            for k in range(j):
                if not inside(c, pts[k]):
                    c = circle3(p, q, pts[k])
    return c


def outline(alpha):
    """The opaque pixels on the mark's edge (enough to find the circle around all of them)."""
    w, h = alpha.size
    px = alpha.load()
    out = []
    for y in range(h):
        row = [x for x in range(w) if px[x, y] > OPAQUE]
        if row:
            out.append((row[0], y))
            out.append((row[-1] + 1, y))
            out.append((row[0], y + 1))
            out.append((row[-1] + 1, y + 1))
    return out


def foreground(mark, circle, size):
    """The mark on a `size` px canvas (108 dp), its circle `MARK_DP` across, in the middle."""
    cx, cy, r = circle
    scale = (MARK_DP / CANVAS_DP * size / 2) / r
    w, h = round(mark.width * scale), round(mark.height * scale)
    small = mark.resize((w, h), Image.LANCZOS)
    out = Image.new("RGBA", (size, size), (0, 0, 0, 0))
    out.alpha_composite(small, (round(size / 2 - cx * scale), round(size / 2 - cy * scale)))
    return out


def glyph(mark):
    """The mark as a glyph, in white, for themed icons (which tint it and use only its alpha):
    the crystals as one shape, and the rock under them (dark, grey, in the lower part) apart from
    them by a thin gap, so it reads as crystals on a rock rather than a blob."""
    px = np.asarray(mark).astype(float)
    rgb, alpha = px[..., :3], px[..., 3]
    chroma = rgb.max(-1) - rgb.min(-1)
    light = rgb @ np.array([0.299, 0.587, 0.114])
    rows = np.arange(px.shape[0])[:, None]
    solid = alpha > 128

    def smooth(m, size):
        img = Image.fromarray((m * 255).astype(np.uint8)).filter(ImageFilter.MedianFilter(size))
        return np.asarray(img) > 128

    rock = smooth(solid & (chroma < 40) & (light < 120) & (rows > 0.62 * px.shape[0]), 15)
    # Opened, so the rock's lighter rim, a thin ring, isn't taken for crystal.
    crystals = Image.fromarray((smooth(solid & ~rock, 11) * 255).astype(np.uint8))
    crystals = crystals.filter(ImageFilter.MinFilter(17)).filter(ImageFilter.MaxFilter(17))
    crystals = np.asarray(crystals) > 128
    around = Image.fromarray((crystals * 255).astype(np.uint8)).filter(ImageFilter.MaxFilter(31))
    rock = rock & ~(np.asarray(around) > 128)
    # Opened, so the slivers the gap leaves at the rock's ends go.
    opened = Image.fromarray((rock * 255).astype(np.uint8))
    opened = opened.filter(ImageFilter.MinFilter(21)).filter(ImageFilter.MaxFilter(21))
    shape = crystals | (np.asarray(opened) > 128)
    out = Image.new("RGBA", mark.size, (255, 255, 255, 0))
    out.putalpha(Image.fromarray((shape * 255).astype(np.uint8)).filter(ImageFilter.GaussianBlur(1.2)))
    return out


def mask(size, shape):
    """A launcher's mask over the visible 72 dp, on a `size` px (108 dp) canvas."""
    m = Image.new("L", (size * 4, size * 4), 0)
    d = ImageDraw.Draw(m)
    s = size * 4
    lo, hi = s * (CANVAS_DP - VISIBLE_DP) / 2 / CANVAS_DP, s * (CANVAS_DP + VISIBLE_DP) / 2 / CANVAS_DP
    if shape == "circle":
        d.ellipse((lo, lo, hi, hi), fill=255)
    elif shape == "rounded":
        d.rounded_rectangle((lo, lo, hi, hi), radius=(hi - lo) * 0.16, fill=255)
    elif shape == "squircle":
        # A superellipse (n = 5), close to One UI's.
        c, r, n = s / 2, (hi - lo) / 2, 5
        pts = []
        for i in range(720):
            t = 2 * math.pi * i / 720
            ct, st = math.cos(t), math.sin(t)
            pts.append((c + r * math.copysign(abs(ct) ** (2 / n), ct), c + r * math.copysign(abs(st) ** (2 / n), st)))
        d.polygon(pts, fill=255)
    elif shape == "teardrop":
        d.rounded_rectangle((lo, lo, hi, hi), radius=(hi - lo) / 2, fill=255)
        d.rectangle(((lo + hi) / 2, (lo + hi) / 2, hi, hi), fill=255)
    return m.resize((size, size), Image.LANCZOS)


def composed(bg, fg):
    out = bg.convert("RGBA")
    out.alpha_composite(fg)
    return out


def legacy(bg, fg, px, shape):
    """A pre-Android 8 icon, `px` across: the visible 72 dp, in the launcher's usual shape."""
    size = bg.width
    full = composed(bg, fg)
    full.putalpha(mask(size, shape))
    lo = round(size * (CANVAS_DP - VISIBLE_DP) / 2 / CANVAS_DP)
    return full.crop((lo, lo, size - lo, size - lo)).resize((px, px), Image.LANCZOS)


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--preview", type=Path, help="also draw the icon under each mask, here")
    args = parser.parse_args()

    mark = Image.open(HERE / "mark-1024.png").convert("RGBA")
    box = mark.getchannel("A").point(lambda a: 255 if a > OPAQUE else 0).getbbox()
    mark = mark.crop(box)
    circle = enclosing_circle(outline(mark.getchannel("A")))
    mono = glyph(mark)
    background = Image.open(HERE / "background-1024.png").convert("RGB")

    for name, density in DENSITIES.items():
        size = round(CANVAS_DP * density)
        fg = foreground(mark, circle, size)
        bg = background.resize((size, size), Image.LANCZOS)
        folder = RES / f"mipmap-{name}"
        fg.save(folder / "ic_launcher_foreground.png", optimize=True)
        bg.save(folder / "ic_launcher_background.png", optimize=True)
        foreground(mono, circle, size).save(folder / "ic_launcher_monochrome.png", optimize=True)
        px = round(LEGACY_DP * density)
        legacy(bg, fg, px, "rounded").save(folder / "ic_launcher.png", optimize=True)
        legacy(bg, fg, px, "circle").save(folder / "ic_launcher_round.png", optimize=True)

    if args.preview:
        args.preview.mkdir(parents=True, exist_ok=True)
        size = 432
        fg = foreground(mark, circle, size)
        bg = background.resize((size, size), Image.LANCZOS)
        shapes = ["circle", "squircle", "rounded", "teardrop"]
        sheet = Image.new("RGBA", (size * len(shapes), size * 2), (236, 236, 240, 255))
        lo = round(size * (CANVAS_DP - VISIBLE_DP) / 2 / CANVAS_DP)
        for i, shape in enumerate(shapes):
            icon = composed(bg, fg)
            icon.putalpha(mask(size, shape))
            sheet.alpha_composite(icon, (i * size, 0))
            themed = Image.new("RGBA", (size, size), (225, 226, 236, 255))
            ink = Image.new("RGBA", (size, size), (64, 66, 110, 255))
            ink.putalpha(foreground(mono, circle, size).getchannel("A"))
            themed.alpha_composite(ink)
            themed.putalpha(mask(size, shape))
            sheet.alpha_composite(themed, (i * size, size))
        d = ImageDraw.Draw(sheet)
        safe = SAFE_DP / CANVAS_DP * size / 2
        for i in range(len(shapes)):
            c = i * size + size / 2
            d.ellipse((c - safe, size / 2 - safe, c + safe, size / 2 + safe), outline=(255, 80, 80, 255), width=1)
        sheet.save(args.preview / "android-icon-masks.png")
        crop = sheet.crop((0, 0, sheet.width, size)).crop((0, lo, sheet.width, size - lo))
        crop.save(args.preview / "android-icon-masks-visible.png")


if __name__ == "__main__":
    main()
