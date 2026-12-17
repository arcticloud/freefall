"""How fonts/<family>/web/<family>.woff2 were made from the families' own
variable fonts (google/fonts, SIL OFL 1.1; the licence is OFL.txt next to
each family): the weight axis cut to 400-700, then subset to Latin, Latin-1,
Latin Extended-A, punctuation, the euro, trade mark and arrows, and Cyrillic
where the family has it (Source Sans 3 only), saved as WOFF2. The pages
inline these files (src/ui/page.rs), so they stay small.

    python web-subset.py <folder with the google/fonts files> <fonts folder>
Needs fonttools and brotli (pip install fonttools brotli).
"""
import io
import sys
from pathlib import Path

from fontTools import subset
from fontTools.ttLib import TTFont
from fontTools.varLib import instancer

SRC = Path(sys.argv[1])
OUT = Path(sys.argv[2])
FAMILIES = {
    "atkinson-hyperlegible": "AtkinsonHyperlegibleNext[wght].ttf",
    "lexend": "Lexend[wght].ttf",
    "source-sans-3": "SourceSans3[wght].ttf",
}
RANGES = [(0x20, 0x7E), (0xA0, 0x17F), (0x2000, 0x206F), (0x20AC, 0x20AC), (0x2122, 0x2122),
          (0x2190, 0x2193), (0x2212, 0x2212), (0x2026, 0x2026), (0x400, 0x45F), (0x490, 0x491)]

for family, name in FAMILIES.items():
    font = TTFont(SRC / name, lazy=False)
    cmap = font.getBestCmap()
    font = instancer.instantiateVariableFont(font, {"wght": (400, 700)})
    buf = io.BytesIO()
    font.save(buf)
    buf.seek(0)
    font = TTFont(buf, lazy=False)
    unicodes = [c for lo, hi in RANGES for c in range(lo, hi + 1) if c in cmap]
    opts = subset.Options()
    opts.flavor = "woff2"
    opts.layout_features = ["kern", "liga", "calt", "ccmp", "locl", "mark", "mkmk", "tnum", "zero"]
    opts.name_IDs = ["*"]
    opts.notdef_outline = True
    sub = subset.Subsetter(opts)
    sub.populate(unicodes=unicodes)
    sub.subset(font)
    out = OUT / family / "web"
    out.mkdir(parents=True, exist_ok=True)
    font.flavor = "woff2"
    font.save(out / (family + ".woff2"))
    print(family, (out / (family + ".woff2")).stat().st_size, "bytes")
