"""Single source of geometry for the chatcli logo and icon set.

Run: python make_icon.py            writes the files in this folder
     python make_icon.py --preview <file.png>   also draws every icon size on light and dark
Every file has a transparent background.
"""
import io
import math
import os
import struct
import sys

from PIL import Image, ImageDraw

OUT = os.path.dirname(os.path.abspath(__file__))
GREEN, PURPLE = "#3cd872", "#7172f4"
# The logo's ">_" is white on dark backgrounds and ink on light ones (two SVGs). An icon has one
# colour for both, because Windows shows it on light and dark: this grey reads on either
# (about 3.4:1 on #f3f3f3, 4.3:1 on #202020).
WHITE, INK, ICON_TEXT = "#ffffff", "#0d0e10", "#7d838c"

# Geometry in reference pixel space (the 320x193 drawing it was traced from).
# A shape is (points, stroke width, colour key).
CH_W = 16
CHEVRON = ([(47, 58), (85, 94), (47, 130)], CH_W)
UNDERSCORE = ([(104, 130), (149, 130)], CH_W)


def bars(w=31.0, dx=53.0, top=(217.5, 68.5), bot=(191.5, 138.5)):
    return [([top, bot], w, "green"), ([(top[0] + dx, top[1]), (bot[0] + dx, bot[1])], w, "purple")]


BARS_STD = bars()
# Small sizes: slightly fatter bars with the gap between them kept clear.
BARS_SMALL = bars(w=33.0, dx=56.0, top=(219.5, 66.5), bot=(193.5, 140.5))


def extent(shapes):
    xs, ys = [], []
    for pts, w, _ in shapes:
        for x, y in pts:
            xs += [x - w / 2, x + w / 2]
            ys += [y - w / 2, y + w / 2]
    return min(xs), min(ys), max(xs), max(ys)


def mark():
    return [(CHEVRON[0], CHEVRON[1], "text"), (UNDERSCORE[0], UNDERSCORE[1], "text")] + BARS_STD


def place(shapes, S, fill):
    """Scales and centres shapes in an SxS square so they fill `fill` of it."""
    x0, y0, x1, y1 = extent(shapes)
    k = min(fill * S / (x1 - x0), fill * S / (y1 - y0))
    cx, cy = (x0 + x1) / 2, (y0 + y1) / 2
    return [([(S / 2 + (x - cx) * k, S / 2 + (y - cy) * k) for x, y in pts], w * k, c) for pts, w, c in shapes]


def colour(key, textcol):
    return {"green": GREEN, "purple": PURPLE, "text": textcol}[key]


# ---------- SVG ----------
def f(v):
    return ("%.2f" % v).rstrip("0").rstrip(".")


def svg(shapes, W, H, textcol):
    paths = []
    for pts, w, c in shapes:
        d = "M" + " L".join(f(x) + " " + f(y) for x, y in pts)
        paths.append(
            '<path d="%s" fill="none" stroke="%s" stroke-width="%s" stroke-linecap="round" stroke-linejoin="round"/>'
            % (d, colour(c, textcol), f(w))
        )
    return '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 %s %s" width="%s" height="%s">\n  %s\n</svg>\n' % (
        f(W), f(H), f(W), f(H), "\n  ".join(paths))


def logo_shapes(pad=4):
    sh = mark()
    x0, y0, x1, y1 = extent(sh)
    moved = [([(x - x0 + pad, y - y0 + pad) for x, y in p], w, c) for p, w, c in sh]
    return moved, (x1 - x0 + 2 * pad, y1 - y0 + 2 * pad)


# ---------- raster (drawn 8x larger, then scaled down) ----------
SS = 8


def capsule(d, p1, p2, w, col):
    r = w / 2
    (x1, y1), (x2, y2) = p1, p2
    L = math.hypot(x2 - x1, y2 - y1)
    if L:
        nx, ny = -(y2 - y1) / L * r, (x2 - x1) / L * r
        d.polygon([(x1 + nx, y1 + ny), (x2 + nx, y2 + ny), (x2 - nx, y2 - ny), (x1 - nx, y1 - ny)], fill=col)
    for x, y in (p1, p2):
        d.ellipse([x - r, y - r, x + r, y + r], fill=col)


def raster(shapes, W, H, textcol):
    im = Image.new("RGBA", (W * SS, H * SS), (0, 0, 0, 0))
    d = ImageDraw.Draw(im)
    for pts, w, c in shapes:
        s = [(x * SS, y * SS) for x, y in pts]
        for a, b in zip(s, s[1:]):
            capsule(d, a, b, w * SS, colour(c, textcol))
    return im.resize((W, H), Image.LANCZOS)


# ---------- icons: the two bars up to 36 px, the whole mark from 48 px ----------
# 16/20/24 = title bar and taskbar at 100% and 125%; 30/36 = the taskbar at 125% and 150%.
SMALL = (16, 20, 24, 30, 32, 36)
LARGE = (48, 64, 128, 256)


def bars_icon_shapes(S):
    return place(list(BARS_SMALL if S <= 24 else BARS_STD), S, 0.94 if S <= 24 else 0.90)


def full_icon_shapes(S):
    return place(mark(), S, 0.92)


def icon_images():
    out = [(S, raster(bars_icon_shapes(S), S, S, ICON_TEXT)) for S in SMALL]
    return out + [(S, raster(full_icon_shapes(S), S, S, ICON_TEXT)) for S in LARGE]


def ico(images):
    blobs = []
    for _, im in images:
        b = io.BytesIO()
        im.save(b, "PNG", optimize=True)
        blobs.append(b.getvalue())
    head = struct.pack("<HHH", 0, 1, len(images))
    off = 6 + 16 * len(images)
    entries = b""
    for (S, _), blob in zip(images, blobs):
        entries += struct.pack("<BBBBHHII", S % 256, S % 256, 0, 0, 1, 32, len(blob), off)
        off += len(blob)
    return head + entries + b"".join(blobs)


def preview(images, path):
    """Each icon at 1x and zoomed (up to 64 px), on a light and a dark background."""
    zoom, pad = 4, 12
    light, dark = "#f3f3f3", "#202020"
    rows = [(im, zoom if S <= 64 else 1) for S, im in images]
    W = pad + 2 * (256 + 64 * zoom + 2 * pad)
    H = pad + sum(im.height * z + pad for im, z in rows)
    sheet = Image.new("RGB", (W, H), light)
    half = W // 2
    ImageDraw.Draw(sheet).rectangle([half, 0, W, H], fill=dark)
    y = pad
    for im, z in rows:
        big = im.resize((im.width * z, im.height * z), Image.NEAREST)
        for x0 in (pad, half + pad):
            sheet.paste(im, (x0, y), im)
            sheet.paste(big, (x0 + 256 + pad, y), big)
        y += im.height * z + pad
    sheet.save(path)


def main():
    L, (lw, lh) = logo_shapes()
    write = lambda name, text: open(os.path.join(OUT, name), "w", newline="\n").write(text)
    write("logo.svg", svg(L, lw, lh, WHITE))
    write("logo-dark-text.svg", svg(L, lw, lh, INK))
    write("icon-full.svg", svg(full_icon_shapes(256), 256, 256, ICON_TEXT))
    write("icon-bars.svg", svg(place(list(BARS_STD), 256, 0.90), 256, 256, ICON_TEXT))
    images = icon_images()
    dict(images)[256].save(os.path.join(OUT, "icon-full-256.png"))
    open(os.path.join(OUT, "chatcli.ico"), "wb").write(ico(images))
    if "--preview" in sys.argv:
        preview(images, sys.argv[sys.argv.index("--preview") + 1])


if __name__ == "__main__":
    main()
    print("ico sizes:", sorted(Image.open(os.path.join(OUT, "chatcli.ico")).info["sizes"]))
