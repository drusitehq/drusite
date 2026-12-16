# SPDX-License-Identifier: AGPL-3.0-or-later
"""Makes the splash screen's layers from the mark (DRU-26): the rock, and each of its five crystals
on its own, so the crystals can grow out of the rock while the app starts (ui/src/splash/).

Every pixel of the mark goes to exactly one layer: the rock (dark, grey, in the lower part, as the
Android glyph finds it), else the front-most crystal whose outline holds it, else the layer nearest
it (a crystal's glow goes with the crystal, the rock's lighter rim with the rock). Laid over each other where they are, the layers are the mark
again, to the pixel.

Writes, in ui/src/splash/: `rock.webp` and `crystal-1.webp` to `crystal-5.webp`, each cut to what it
holds, at 640 px for the whole mark (three times the 208 px it is at most on screen), and
`layers.css`, which puts each layer where it is in the mark (in percent of it) and says where each
crystal grows from. With `--check PNG`, also writes the layers laid back over each other, to
compare with the mark.

    python3 design/icon/splash.py [--check PNG]

Needs Pillow and NumPy.
"""

import argparse
from pathlib import Path

import numpy as np
from PIL import Image, ImageDraw, ImageFilter

HERE = Path(__file__).resolve().parent
OUT = HERE.parent.parent / "ui/src/splash"
SIZE = 1024
SCALE = 0.625

# Each crystal's outline in the 1024 px mark, front-most first (a pixel in two outlines is the
# first's), and the point on the rock it grows from. Back to front: the tall one in the middle,
# the two at the sides, the two small ones in front.
CRYSTALS = [
    # The small one in front, on the left.
    ([(380, 494), (468, 576), (506, 830), (440, 864), (342, 824), (300, 612)], (410, 846)),
    # The small one in front, on the right.
    ([(706, 488), (788, 606), (774, 802), (702, 858), (618, 864), (550, 772), (606, 578)], (664, 858)),
    # The left one.
    ([(212, 306), (334, 392), (364, 520), (352, 784), (196, 780), (148, 604), (132, 440)], (252, 780)),
    # The right one.
    ([(790, 194), (888, 334), (884, 604), (852, 786), (700, 792), (650, 560), (652, 440), (666, 296)], (774, 790)),
    # The tall one in the middle, behind the rest.
    ([(515, 12), (652, 184), (654, 560), (650, 790), (356, 794), (346, 450), (376, 156)], (508, 796)),
]
# The order they grow in: front to back, the small ones in front first, then the sides, then the
# tall one behind them, so each grows up behind what's already there.
GROWTH = [1, 2, 3, 4, 5]


def rock_of(px):
    """The rock: solid, grey and dark, in the lower part (as android.py's glyph finds it)."""
    rgb = px[..., :3].astype(np.int16)
    solid = px[..., 3] > 24
    chroma = rgb.max(-1) - rgb.min(-1)
    light = rgb.mean(-1)
    rows = np.arange(px.shape[0])[:, None]
    rock = solid & (chroma < 40) & (light < 120) & (rows > 0.62 * px.shape[0])
    # Smoothed, so a speck of grey in a crystal isn't rock, nor a glint on the rock crystal.
    img = Image.fromarray((rock * 255).astype(np.uint8)).filter(ImageFilter.GaussianBlur(4))
    return np.asarray(img) > 128


def labels(px):
    """Each pixel's layer: 0 the rock, 1 to 5 a crystal (as in CRYSTALS), -1 nothing."""
    solid = px[..., 3] > 0
    out = np.full(px.shape[:2], -1, np.int8)
    for i, (outline, _) in reversed(list(enumerate(CRYSTALS))):
        shape = Image.new("L", (SIZE, SIZE))
        ImageDraw.Draw(shape).polygon(outline, fill=255)
        out[(np.asarray(shape) > 0) & solid] = i + 1
    out[rock_of(px)] = 0
    # What's in no outline goes with the layer nearest it: the glow at a crystal's edge with the
    # crystal, the rock's lighter rim with the rock.
    left = solid & (out == -1)
    grown = out.copy()
    while left.any():
        spread = grown.copy()
        for dy, dx in ((0, 1), (0, -1), (1, 0), (-1, 0)):
            moved = np.roll(grown, (dy, dx), (0, 1))
            spread = np.where((spread < 0) & (moved >= 0), moved, spread)
        newly = left & (spread >= 0)
        if not newly.any():
            break
        out[newly] = spread[newly]
        left &= ~newly
        grown = spread
    out[left] = 0
    return out


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--check", type=Path, help="write the layers laid back together here")
    args = parser.parse_args()

    mark = Image.open(HERE / "mark-1024.png").convert("RGBA")
    px = np.asarray(mark)
    layer_of = labels(px)
    OUT.mkdir(exist_ok=True)
    css = [
        "/* SPDX-License-Identifier: AGPL-3.0-or-later */",
        "",
        "/* Where each layer of the mark is, in percent of it, and where each crystal grows from.",
        "   Made by design/icon/splash.py: change that, not this. */",
        "",
    ]
    check = Image.new("RGBA", mark.size)
    pct = lambda v: f"{v / SIZE * 100:.3f}%"  # noqa: E731
    for n in range(len(CRYSTALS) + 1):
        layer = px.copy()
        layer[..., 3] = np.where(layer_of == n, px[..., 3], 0)
        img = Image.fromarray(layer)
        check.alpha_composite(img)
        box = img.getbbox()
        name = "rock" if n == 0 else f"crystal-{n}"
        small = img.crop(box)
        small = small.resize(
            (round(small.width * SCALE), round(small.height * SCALE)), Image.LANCZOS
        )
        small.save(OUT / f"{name}.webp", "WEBP", quality=90, alpha_quality=100, method=6)
        x0, y0, x1, y1 = box
        rule = [
            f".splash-{name} {{",
            f"  left: {pct(x0)};",
            f"  top: {pct(y0)};",
            f"  width: {pct(x1 - x0)};",
            f"  height: {pct(y1 - y0)};",
        ]
        if n:
            ox, oy = CRYSTALS[n - 1][1]
            order = GROWTH.index(n)
            rule += [
                f"  transform-origin: {(ox - x0) / (x1 - x0) * 100:.2f}% {(oy - y0) / (y1 - y0) * 100:.2f}%;",
                f"  --order: {order};",
            ]
        css += rule + ["}", ""]
    (OUT / "layers.css").write_text("\n".join(css).rstrip() + "\n")
    if args.check:
        check.save(args.check)
        diff = np.abs(np.asarray(check).astype(int) - px.astype(int)).max()
        print(f"laid back together, the layers differ from the mark by at most {diff}")


if __name__ == "__main__":
    main()
