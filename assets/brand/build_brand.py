"""Builds the TakeBoard logo files from one source of truth.

Outputs (all next to this script unless noted):
  takeboard-wordmark.svg        wordmark for light backgrounds
  takeboard-wordmark-dark.svg   wordmark for dark backgrounds
  takeboard-icon.svg            app icon (1024 x 1024, macOS grid)
  favicon-32.png, icon-*.png    raster sizes of the icon
  ../../crates/app/icons/       Tauri icons (png sizes + icon.icns)

The wordmark text is outlined from Source Sans Pro (SIL Open Font License), so the SVGs do
not depend on installed fonts. Run: python3 assets/brand/build_brand.py
"""

import shutil
import subprocess
import tempfile
from pathlib import Path

from fontTools.pens.svgPathPen import SVGPathPen
from fontTools.pens.transformPen import TransformPen
from fontTools.ttLib import TTFont
from PIL import Image, ImageDraw

HERE = Path(__file__).resolve().parent
APP_ICONS = HERE.parent.parent / "crates" / "app" / "icons"

# ---- brand tokens -----------------------------------------------------------------------
REC_RED = "#d92b2b"  # same as --rec in crates/app/ui/style.css
INK = "#1d1d1f"  # "Take" on light, icon background
PAPER = "#ffffff"  # "Take" on dark, the T in the icon
GREY = "#8e8e93"  # "Board"

FONT_BOLD = "/Library/Fonts/SourceSansPro-Bold.otf"
FONT_REGULAR = "/Library/Fonts/SourceSansPro-Regular.otf"


# ---- wordmark ---------------------------------------------------------------------------
def pair_kerning(font, left, right):
    """Kerning from the GPOS PairPos lookups (formats 1 and 2), in font units."""
    if "GPOS" not in font:
        return 0
    gpos = font["GPOS"].table
    total = 0
    for lookup in gpos.LookupList.Lookup:
        subtables = lookup.SubTable
        if lookup.LookupType == 9:
            subtables = [s.ExtSubTable for s in subtables]
        elif lookup.LookupType != 2:
            continue
        for st in subtables:
            if getattr(st, "LookupType", 2) != 2 or left not in st.Coverage.glyphs:
                continue
            if st.Format == 1:
                pset = st.PairSet[st.Coverage.glyphs.index(left)]
                for rec in pset.PairValueRecord:
                    if rec.SecondGlyph == right and rec.Value1:
                        return getattr(rec.Value1, "XAdvance", 0) or 0
            elif st.Format == 2:
                c1 = st.ClassDef1.classDefs.get(left, 0)
                c2 = st.ClassDef2.classDefs.get(right, 0)
                v = st.Class1Record[c1].Class2Record[c2].Value1
                if v and getattr(v, "XAdvance", 0):
                    return v.XAdvance
    return total


def text_paths(font_path, text, x0, size):
    """Returns (svg path data, advance in px). Baseline at y = 0, y grows down."""
    font = TTFont(font_path)
    glyphs = font.getGlyphSet()
    cmap = font.getBestCmap()
    scale = size / font["head"].unitsPerEm
    x = 0.0
    parts = []
    names = [cmap[ord(c)] for c in text]
    for i, name in enumerate(names):
        pen = SVGPathPen(glyphs, ntos=lambda v: f"{v:.2f}".rstrip("0").rstrip("."))
        glyphs[name].draw(TransformPen(pen, (scale, 0, 0, -scale, x0 + x * scale, 0)))
        parts.append(pen.getCommands())
        x += glyphs[name].width
        if i + 1 < len(names):
            x += pair_kerning(font, name, names[i + 1])
    return " ".join(parts), x * scale


def wordmark_svg(take_fill, board_fill):
    size = 100.0  # em in px
    cap = 660 / 1000 * size  # Source Sans Pro cap height
    dot_r = 0.45 * cap
    gap = 0.9 * dot_r
    pad = 0.1 * size

    dot_cx = pad + dot_r
    text_x = dot_cx + dot_r + gap
    take_d, take_w = text_paths(FONT_BOLD, "Take", text_x, size)
    board_d, board_w = text_paths(FONT_REGULAR, "Board", text_x + take_w, size)

    top = pad + cap * 0.05
    baseline = top + cap
    width = text_x + take_w + board_w + pad
    height = baseline + pad + 0.05 * size
    dot_cy = baseline - cap / 2
    return f"""<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {width:.1f} {height:.1f}" role="img" aria-label="TakeBoard">
  <circle cx="{dot_cx:.2f}" cy="{dot_cy:.2f}" r="{dot_r:.2f}" fill="{REC_RED}"/>
  <g transform="translate(0 {baseline:.2f})">
    <path fill="{take_fill}" d="{take_d}"/>
    <path fill="{board_fill}" d="{board_d}"/>
  </g>
</svg>
"""


# ---- icon -------------------------------------------------------------------------------
# macOS icon grid: 1024 canvas, 824 rounded square inset by 100.
TILE = (100, 100, 924, 924)
TILE_R = 185
CIRCLE = (512, 512, 262)
BAR_W, BAR_H, STEM_W, T_H = 268, 66, 66, 292
T_TOP = 512 - T_H / 2
T_CORNER = 10


def t_rects():
    bar = (512 - BAR_W / 2, T_TOP, 512 + BAR_W / 2, T_TOP + BAR_H)
    stem = (512 - STEM_W / 2, T_TOP, 512 + STEM_W / 2, T_TOP + T_H)
    return bar, stem


def icon_svg():
    bar, stem = t_rects()

    def rect(r):
        x0, y0, x1, y1 = r
        return (
            f'<rect x="{x0:g}" y="{y0:g}" width="{x1 - x0:g}" height="{y1 - y0:g}" '
            f'rx="{T_CORNER}" fill="{PAPER}"/>'
        )

    cx, cy, r = CIRCLE
    return f"""<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1024 1024" role="img" aria-label="TakeBoard">
  <rect x="100" y="100" width="824" height="824" rx="{TILE_R}" fill="{INK}"/>
  <circle cx="{cx}" cy="{cy}" r="{r}" fill="{REC_RED}"/>
  {rect(bar)}
  {rect(stem)}
</svg>
"""


def icon_png(px):
    ss = 4  # supersampling
    big = 1024 * ss
    img = Image.new("RGBA", (big, big), (0, 0, 0, 0))
    d = ImageDraw.Draw(img)

    def s(box):
        return tuple(v * ss for v in box)

    d.rounded_rectangle(s(TILE), radius=TILE_R * ss, fill=INK)
    cx, cy, r = CIRCLE
    d.ellipse(s((cx - r, cy - r, cx + r, cy + r)), fill=REC_RED)
    for rect in t_rects():
        d.rounded_rectangle(s(rect), radius=T_CORNER * ss, fill=PAPER)
    return img.resize((px, px), Image.LANCZOS)


def build_icns(dest):
    sizes = [16, 32, 128, 256, 512]
    with tempfile.TemporaryDirectory() as tmp:
        iconset = Path(tmp) / "icon.iconset"
        iconset.mkdir()
        for n in sizes:
            icon_png(n).save(iconset / f"icon_{n}x{n}.png")
            icon_png(n * 2).save(iconset / f"icon_{n}x{n}@2x.png")
        subprocess.run(["iconutil", "-c", "icns", str(iconset), "-o", str(dest)], check=True)


def main():
    (HERE / "takeboard-wordmark.svg").write_text(wordmark_svg(INK, GREY))
    (HERE / "takeboard-wordmark-dark.svg").write_text(wordmark_svg(PAPER, GREY))
    (HERE / "takeboard-icon.svg").write_text(icon_svg())
    icon_png(32).save(HERE / "favicon-32.png")
    icon_png(180).save(HERE / "icon-180.png")  # apple-touch-icon for the iPad display
    icon_png(1024).save(HERE / "icon-1024.png")

    APP_ICONS.mkdir(parents=True, exist_ok=True)
    icon_png(32).save(APP_ICONS / "32x32.png")
    icon_png(128).save(APP_ICONS / "128x128.png")
    icon_png(256).save(APP_ICONS / "128x128@2x.png")
    icon_png(1024).save(APP_ICONS / "icon.png")
    build_icns(APP_ICONS / "icon.icns")
    shutil.copy(HERE / "takeboard-wordmark-dark.svg", HERE.parent.parent / "crates" / "app" / "ui" / "wordmark-dark.svg")
    print("ok")


if __name__ == "__main__":
    main()
