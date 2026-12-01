"""Makes the desktop's UI font data from the Open Sans TrueType files.

    python -I gfx/tools/make_ui_font.py            (from the repository root)

Reads third_party/fonts/open-sans/OpenSans-Regular.ttf and OpenSans-Bold.ttf and writes
third_party/fonts/open-sans/ui-font.dat: the printable ASCII characters (0x20-0x7E) of both faces,
rasterised by FreeType (through Pillow) with the font's hinting and no anti-aliasing (1 bit per
pixel), at the sizes of the desktop's UI scales. The output is committed, so building VexOS needs
neither Pillow nor the TrueType files; run this again only to change the sizes or the font.

The format is read by gfx/src/uifont.rs, which describes it. Everything is little-endian:

    0       "VXUF", u16 version (1), u16 n = length of the notice
    8       the notice: n bytes of ASCII text (the font's copyright and license)
    then    zero bytes up to a multiple of 4, then u16 strike count, u16 0
    then    one 24-byte entry per strike:
              u16 px, u8 flags (1 = bold), u8 first character, u8 count,
              u8 ascent, u8 descent, u8 cap height, u8 x-height, 3 zero bytes,
              u32 glyph table offset, u32 bitmap offset, u32 bitmap length
    glyphs  12 bytes per character: u8 advance, i8 left, i8 top (rows above the baseline),
              u8 width, u8 height, 3 zero bytes, u32 offset of its bits in the strike's bitmap
    bitmaps a glyph's rows one after another, 1 bit per pixel, most significant bit first,
              starting on a byte

The notice is part of the file on purpose: the data is a Modified Version of Open Sans under the
SIL Open Font License 1.1 and must carry its copyright and license, never the VexOS license.
"""

import hashlib
import os
import struct
import sys

from PIL import ImageFont, features

# The UI font's pixel sizes: round(12 x S) at the UI scales 100, 150, 200, 250, 300, 400 and 800%.
SIZES = (12, 18, 24, 30, 36, 48, 96)
FIRST, LAST = 0x20, 0x7E

NOTICE = (
    "VexOS UI font data, converted from Open Sans {version} by the VexOS build\n"
    "(gfx/tools/make_ui_font.py); not made by the original authors.\n"
    "Copyright 2020 The Open Sans Project Authors (https://github.com/googlefonts/opensans)\n"
    "This Font Software is licensed under the SIL Open Font License, Version 1.1.\n"
    "The license is in OFL.txt next to this file, and at https://openfontlicense.org\n"
)


def glyph(font, ch):
    """(advance, left, top, width, height, rows of 0/1) of one character, cropped to its ink."""
    advance = font.getlength(ch, mode="1")
    if advance != int(advance):
        sys.exit(f"{ch!r}: advance {advance} is not whole")
    ascent, _ = font.getmetrics()
    mask, (ox, oy) = font.getmask2(ch, mode="1")
    w, h = mask.size
    px = [[1 if mask.getpixel((x, y)) else 0 for x in range(w)] for y in range(h)]
    ink_rows = [y for y in range(h) if any(px[y])]
    ink_cols = [x for x in range(w) if any(px[y][x] for y in range(h))]
    if not ink_rows:
        return int(advance), 0, 0, 0, 0, []
    y0, y1, x0, x1 = ink_rows[0], ink_rows[-1] + 1, ink_cols[0], ink_cols[-1] + 1
    rows = [row[x0:x1] for row in px[y0:y1]]
    left = ox + x0
    top = ascent - (oy + y0)
    return int(advance), left, top, x1 - x0, y1 - y0, rows


def pack(rows):
    bits = [b for row in rows for b in row]
    out = bytearray((len(bits) + 7) // 8)
    for i, b in enumerate(bits):
        if b:
            out[i // 8] |= 0x80 >> (i % 8)
    return bytes(out)


def strike(path, px, bold):
    font = ImageFont.truetype(path, px, layout_engine=ImageFont.Layout.BASIC)
    ascent, descent = font.getmetrics()
    glyphs, bitmap = [], bytearray()
    for code in range(FIRST, LAST + 1):
        adv, left, top, w, h, rows = glyph(font, chr(code))
        for name, v, lo, hi in (("advance", adv, 0, 255), ("left", left, -128, 127), ("top", top, -128, 127), ("width", w, 0, 255), ("height", h, 0, 255)):
            if not lo <= v <= hi:
                sys.exit(f"{px} px {chr(code)!r}: {name} {v} does not fit")
        glyphs.append(struct.pack("<BbbBB3xI", adv, left, top, w, h, len(bitmap)))
        bitmap += pack(rows)
    cap = glyph(font, "H")[2]
    x_height = glyph(font, "x")[2]
    return dict(px=px, bold=bold, ascent=ascent, descent=descent, cap=cap, x_height=x_height, glyphs=b"".join(glyphs), bitmap=bytes(bitmap))


def version_of(path):
    from fontTools.ttLib import TTFont

    text = TTFont(path)["name"].getDebugName(5) or "?"
    return text.split(";")[0].strip()


def main():
    root = os.path.abspath(os.path.join(os.path.dirname(__file__), "..", ".."))
    folder = os.path.join(root, "third_party", "fonts", "open-sans")
    regular = os.path.join(folder, "OpenSans-Regular.ttf")
    bold = os.path.join(folder, "OpenSans-Bold.ttf")
    notice = NOTICE.format(version=version_of(regular)).encode("ascii")

    strikes = [strike(regular, px, False) for px in SIZES] + [strike(bold, px, True) for px in SIZES]

    head = b"VXUF" + struct.pack("<HH", 1, len(notice)) + notice
    head += b"\0" * (-len(head) % 4)
    head += struct.pack("<HH", len(strikes), 0)
    offset = len(head) + 24 * len(strikes)
    table, body = bytearray(), bytearray()
    for s in strikes:
        glyph_at = offset + len(body)
        body += s["glyphs"]
        bits_at = offset + len(body)
        body += s["bitmap"]
        body += b"\0" * (-len(body) % 4)
        table += struct.pack(
            "<HBBBBBBB3xIII",
            s["px"], 1 if s["bold"] else 0, FIRST, LAST - FIRST + 1,
            s["ascent"], s["descent"], s["cap"], s["x_height"],
            glyph_at, bits_at, len(s["bitmap"]),
        )
    data = head + bytes(table) + bytes(body)
    out = os.path.join(folder, "ui-font.dat")
    with open(out, "wb") as f:
        f.write(data)
    print(f"{out}: {len(data)} bytes, FreeType {features.version('freetype2')}, sha256 {hashlib.sha256(data).hexdigest()}")
    for s in strikes:
        print(f"  {s['px']:3} px {'bold   ' if s['bold'] else 'regular'} ascent {s['ascent']:3} descent {s['descent']:2} cap {s['cap']:2} x-height {s['x_height']:2}  {len(s['bitmap'])} bitmap bytes")


if __name__ == "__main__":
    main()
