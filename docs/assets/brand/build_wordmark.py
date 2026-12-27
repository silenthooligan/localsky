"""Draws the LOCALSKY wordmark beside the brand mark, as the app and localsky.io show it.

The letters are DM Sans Bold as outlines, so the picture needs no font. Run from anywhere:
    python docs/assets/brand/build_wordmark.py
Needs fontTools. Writes wordmark-light.svg (for light pages) and wordmark-dark.svg (for dark pages).
"""
import re
from pathlib import Path

from fontTools.pens.boundsPen import BoundsPen
from fontTools.pens.svgPathPen import SVGPathPen
from fontTools.pens.transformPen import TransformPen
from fontTools.svgLib.path import parse_path
from fontTools.ttLib import TTFont

HERE = Path(__file__).resolve().parent
REPO = HERE.parents[2]
SIZE, SPACING = 60, 0.1  # letter size, and the space between letters as a part of it
MARK, GAP = 104, 26  # height of the mark, and the space beside it
COLORS = {'light': ('#182c2b', '#126089'), 'dark': ('#e4e8e1', '#7fbfe6')}  # LOCAL, SKY


def letters(font, text, x, baseline):
    glyphs, names, scale = font.getGlyphSet(), font.getBestCmap(), SIZE / font['head'].unitsPerEm
    pen = SVGPathPen(glyphs, ntos=lambda n: f'{n:.2f}'.rstrip('0').rstrip('.'))
    for letter in text:
        glyph = glyphs[names[ord(letter)]]
        glyph.draw(TransformPen(pen, (scale, 0, 0, -scale, x, baseline)))
        x += glyph.width * scale + SIZE * SPACING
    return pen.getCommands(), x


def main():
    font = TTFont(REPO / 'docs/src/theme/fonts/dm-sans-bold.ttf')
    mark = (REPO / 'public/brand-mark.svg').read_text(encoding='utf-8')
    edges = BoundsPen(None)
    paths = re.findall(r'<path [^>]*>', mark)
    for path in paths:
        parse_path(re.search(r' d="([^"]+)"', path).group(1), edges)
    left, top, right, bottom = edges.bounds
    scale = MARK / (bottom - top)
    cap = font['OS/2'].sCapHeight / font['head'].unitsPerEm * SIZE
    baseline = MARK / 2 + cap / 2
    local, x = letters(font, 'LOCAL', (right - left) * scale + GAP, baseline)
    sky, x = letters(font, 'SKY', x, baseline)
    width = round(x - SIZE * SPACING)
    for page, (ink, blue) in COLORS.items():
        svg = (f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {width} {MARK}" width="{width}" height="{MARK}" '
               f'role="img" aria-label="LocalSky"><title>LocalSky</title>'
               f'<g transform="scale({scale:.5f}) translate({-left:.1f} {-top:.1f})">{"".join(paths)}</g>'
               f'<path fill="{ink}" d="{local}"/><path fill="{blue}" d="{sky}"/></svg>\n')
        (HERE / f'wordmark-{page}.svg').write_text(svg, encoding='utf-8', newline='\n')


if __name__ == '__main__':
    main()
