"""Draws the icon of Better Mic: a microphone whose head is three bars of sound.

    py -3.12 tools/make_icon.py app/app.ico [sheet.png]

Every size is drawn for itself on its own grid of pixels, so that the bars of the small ones are sharp. `sheet.png` shows
all of them on the taskbars of Windows.
"""
import io
import struct
import sys

from PIL import Image, ImageDraw

TILE = (0x1B, 0x1A, 0x17)
EDGE = (0x3A, 0x38, 0x33)
PAPER = (0xF4, 0xF1, 0xE9)
CORAL = (0xFF, 0x6A, 0x3D)

# For each size, in pixels: radius of the tile, width of a bar, gap, top and bottom of the outer bars, how much the middle
# one is longer at each end, thickness of the holder, gap to it, where its arms begin, bottom of
# the stem.
HAND = {
    16: (4, 2, 1, 4, 8, 2, 1, 1, 7, 14),
    20: (5, 2, 1, 5, 10, 2, 2, 1, 8, 18),
    24: (6, 4, 1, 5, 12, 2, 2, 1, 10, 21),
    28: (7, 4, 1, 6, 14, 2, 2, 2, 11, 25),
    32: (8, 4, 2, 7, 16, 3, 2, 2, 13, 28),
    40: (10, 6, 2, 9, 20, 3, 3, 2, 16, 35),
    48: (12, 6, 3, 11, 24, 4, 3, 3, 20, 42),
}
SIZES = [16, 20, 24, 28, 32, 40, 48, 64, 96, 128, 256]


def shape(size):
    if size in HAND:
        return HAND[size]
    u = size / 64
    r = lambda v: round(v * u)
    even = lambda v: 2 * round(v * u / 2)
    return (r(15), even(8), r(3), r(14), r(32), r(5), r(4), r(4), r(27), r(56))


def draw(size):
    radius, bar, gap, top, bottom, more, thick, off, arms, foot = shape(size)
    s = 16 if size <= 64 else 8 if size <= 128 else 4
    im = Image.new("RGBA", (size * s, size * s), (*TILE, 0))
    d = ImageDraw.Draw(im)
    d.rounded_rectangle((0, 0, size * s - 1, size * s - 1), radius * s, fill=(*EDGE, 255))
    line = s if size < 96 else s * size // 96
    d.rounded_rectangle((line, line, size * s - 1 - line, size * s - 1 - line), radius * s - line, fill=(*TILE, 255))
    c = size * s / 2

    def box(x0, y0, x1, y1, r, colour):
        d.rounded_rectangle((x0, y0, x1 - 1, y1 - 1), r, fill=(*colour, 255))

    half = bar * s / 2
    step = (bar + gap) * s
    for i, colour in ((-1, PAPER), (0, CORAL), (1, PAPER)):
        m = more * s if i == 0 else 0
        box(c + i * step - half, top * s - m, c + i * step + half, bottom * s + m, half, colour)
    # The holder: half a ring under the head, with short arms.
    inner = step + half + off * s
    outer = inner + thick * s
    low = (bottom + more) * s + off * s
    middle = low - inner
    start = min(arms * s, middle)
    ring = Image.new("L", im.size, 0)
    r = ImageDraw.Draw(ring)
    r.rectangle((c - outer, middle, c + outer - 1, im.size[1]), fill=0)
    r.pieslice((c - outer, middle - outer, c + outer - 1, middle + outer - 1), 0, 180, fill=255)
    r.rectangle((c - outer, start, c + outer - 1, middle), fill=255)
    r.pieslice((c - inner, middle - inner, c + inner - 1, middle + inner - 1), 0, 180, fill=0)
    r.rectangle((c - inner, 0, c + inner - 1, middle), fill=0)
    cap = thick * s / 2
    for x in (c - outer, c + inner):
        r.ellipse((x, start - cap, x + thick * s - 1, start + cap - 1), fill=255)
    stem = max(thick, 2 if size % 2 == 0 else thick) * s / 2
    r.rounded_rectangle((c - stem, middle + inner, c + stem - 1, foot * s - 1), min(stem, s), fill=255)
    im.paste(Image.new("RGBA", im.size, (*PAPER, 255)), (0, 0), ring)
    return im.resize((size, size), Image.BOX)


def bmp(im):
    w, h = im.size
    head = struct.pack("<IiiHHIIiiII", 40, w, h * 2, 1, 32, 0, w * h * 4, 0, 0, 0, 0)
    r, g, b, a = im.split()
    pixels = Image.merge("RGBA", (b, g, r, a)).transpose(Image.FLIP_TOP_BOTTOM).tobytes()
    return head + pixels + bytes(((w + 31) // 32 * 4) * h)


def main():
    pictures = {n: draw(n) for n in SIZES}
    blobs = []
    for n, im in pictures.items():
        if n == 256:
            f = io.BytesIO()
            im.save(f, "PNG", optimize=True)
            blobs.append(f.getvalue())
        else:
            blobs.append(bmp(im))
    at = 6 + 16 * len(SIZES)
    out = struct.pack("<HHH", 0, 1, len(SIZES))
    for n, b in zip(SIZES, blobs):
        out += struct.pack("<BBBBHHII", n % 256, n % 256, 0, 0, 1, 32, len(b), at)
        at += len(b)
    with open(sys.argv[1], "wb") as f:
        f.write(out + b"".join(blobs))
    if len(sys.argv) > 2:
        sheet = Image.new("RGB", (1180, 620), (0x20, 0x20, 0x20))
        ImageDraw.Draw(sheet).rectangle((0, 310, 1180, 620), fill=(0xEE, 0xEE, 0xEE))
        for y in (0, 310):
            x = 12
            for n in SIZES[:8]:
                k = 5 if n <= 24 else 2
                sheet.paste(pictures[n].resize((n * k, n * k), Image.NEAREST), (x, y + 12), pictures[n].resize((n * k, n * k), Image.NEAREST))
                sheet.paste(pictures[n], (x, y + 160), pictures[n])
                x += n * k + 12
            sheet.paste(pictures[256].resize((128, 128), Image.LANCZOS), (x, y + 160), pictures[256].resize((128, 128), Image.LANCZOS))
        sheet.save(sys.argv[2])


main()
