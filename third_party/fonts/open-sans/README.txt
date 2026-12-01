Open Sans (the desktop's UI font)
=================================

These files are font software by The Open Sans Project Authors. They are
licensed under the SIL Open Font License 1.1 (OFL.txt in this folder), not
under the VexOS license (NCSASL), and they keep that license wherever they
are copied.

Name:      Open Sans, Regular and Bold (static TrueType)
Version:   3.003
Copyright: Copyright 2020 The Open Sans Project Authors
           (https://github.com/googlefonts/opensans)
License:   SIL Open Font License 1.1 (OFL 1.1), no Reserved Font Name
Source:    https://github.com/googlefonts/opensans
           commit 6cbc400d4855abee59d85c4ed871d510399bce7b
Downloaded: 2026-12-01, from
  https://raw.githubusercontent.com/googlefonts/opensans/6cbc400d4855abee59d85c4ed871d510399bce7b/fonts/ttf/OpenSans-Regular.ttf
  https://raw.githubusercontent.com/googlefonts/opensans/6cbc400d4855abee59d85c4ed871d510399bce7b/fonts/ttf/OpenSans-Bold.ttf
  https://raw.githubusercontent.com/googlefonts/opensans/6cbc400d4855abee59d85c4ed871d510399bce7b/OFL.txt

Files                  SHA-256
OpenSans-Regular.ttf   c53aceea2dcf5b4098099c0c4d0a061d17e178a049317b42a422b1a9f7f8eb59
OpenSans-Bold.ttf      27da758f4dcac9a65abe914c13b463b42982b9909bc65713424099f4810bd1e6
OFL.txt                01cd5ffb3a528c219a86e49a814c6c53bd8a69b9a3c305dd237074ba1c811af7
ui-font.dat            (generated, see below)

ui-font.dat is a Modified Version of Open Sans under the OFL: converted by
the VexOS build; not made by the original authors. It holds the printable
ASCII characters (0x20-0x7E) of both faces, rasterised by FreeType 2.13.3
(through Pillow) with the font's hinting and without anti-aliasing (1 bit
per pixel), at 12, 18, 24, 30, 36, 48 and 96 pixels. The file begins with
the copyright and license notice. It was made with

    python -I gfx/tools/make_ui_font.py

from the repository root. The converter is VexOS code; the data it writes
is under the OFL. The format is described in gfx/src/uifont.rs.

In VexOS the font is called "the UI font". The authors' names are credited
(THIRD-PARTY-NOTICES, /docs/credits.txt) and not used to promote VexOS.
