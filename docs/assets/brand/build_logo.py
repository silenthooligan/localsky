"""Draws the LocalSky mark and every picture made from it.

The mark is circles and lines after reference.jpg. Run this after a change to it, then
render_png.cjs for the icons that have to be PNG:

    python docs/assets/brand/build_logo.py
    node docs/assets/brand/render_png.cjs

The wordmark needs fontTools; its letters are DM Sans Bold as outlines, so it needs no font.
"""
from math import cos, radians, sin, sqrt
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPO = HERE.parents[2]
PUBLIC = REPO / 'app/public'
TEAL, BLUE, NIGHT, WHITE = '#149c92', '#1490dc', '#0b1220', '#ffffff'
FRAME = 512

CLOUD, WATER = 24.3, 23.5  # line widths
LEFT, TOP, RIGHT, BOTTOM = -232.3, 19.5, 232.3, 466.0  # its edges; the origin is the middle, above the cloud


def n(*values):
    return ' '.join(f'{round(v, 1) + 0:.1f}'.removesuffix('.0') for v in values)


def arc(cy, r, half):
    """An arch around (0, cy), `half` degrees to each side of the top."""
    x, y = r * sin(radians(half)), cy - r * cos(radians(half))
    return f'M{n(-x, y)}A{n(r, r)} 0 0 1 {n(x, y)}'


def both(path):
    """The left side's path, and its mirror image."""
    return path(-1) + path(1)


def cloud_side(s):
    sweep = 0 if s < 0 else 1
    return (f'M{n(s * 46.4, 175.7)}L{n(s * 56.4, 165.8)}A113.6 113.6 0 0 {sweep} {n(s * 136.8, 132.5)}'
            f'A83.3 83.3 0 0 {sweep} {n(s * 136.8, 299.1)}H{n(s * 134)}')


def cloud_foot(s):
    return f'M{n(s * 138, 286.95)}H{n(s * 50.5)}A69 69 0 0 {0 if s < 0 else 1} {n(s * 63.8, 311.25)}H{n(s * 138)}Z'


def pin():
    inner, middle = BOTTOM - CLOUD * sqrt(2), 334.8
    r = (inner - middle) / sqrt(2)  # the clear space around the drop touches the pin's inner edge
    d = r / sqrt(2)
    return (f'M-131 335H{n(-r)}A{n(r, r)} 0 0 0 {n(-d, middle + d)}L{n(0, inner)}L{n(d, middle + d)}'
            f'A{n(r, r)} 0 0 0 {n(r, 335)}H131L{n(0, BOTTOM)}Z')


def water_band():
    end = radians(47)
    ex, ey = 136.8 - 55.3 * sin(end), 180.85 + 55.3 * (1 - cos(end))
    return (f'M{n(-ex, ey)}A55.3 55.3 0 0 0 {n(-136.8, 180.85)}A35.4 35.4 0 0 0 {n(-136.8, 251.65)}H-86.5L{n(-9.2, 174.35)}'
            f'A13 13 0 0 1 {n(9.2, 174.35)}L{n(86.5, 251.65)}H136.8A35.4 35.4 0 0 0 {n(136.8, 180.85)}A55.3 55.3 0 0 0 {n(ex, ey)}')


DROP = 'M0 245C12 272 45.8 306 45.8 334.8A45.8 45.8 0 0 1 -45.8 334.8C-45.8 306 -12 272 0 245Z'
SHINE = 'M-22 311.5C-34 327 -34 346 -23 357.5C-14 366.5 -2 368 10 365.2C-14 359.5 -27 338 -22 311.5Z'
BEHIND = 'M-17.7 219.6L14 190L32 207C24 219 4 228.5 -17.7 219.6Z'


def mark(cloud, water):
    """The mark's shapes in two colors, as SVG."""
    return (f'<g fill="none" stroke="{cloud}" stroke-width="{CLOUD}"><path d="{arc(165.5, 133.85, 74)}"/><path d="{both(cloud_side)}"/></g>'
            f'<path fill="{cloud}" d="{both(cloud_foot)}{pin()}{BEHIND}"/>'
            f'<path fill="none" stroke="{water}" stroke-width="{WATER}" d="{arc(171.2, 91.4, 51)}{arc(177, 51, 42)}{water_band()}"/>'
            f'<path fill="{water}" fill-rule="evenodd" d="{DROP}{SHINE}"/>')


def picture(width, height, content):
    return (f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {width} {height}" width="{width}" height="{height}" '
            f'role="img" aria-label="LocalSky"><title>LocalSky</title>{content}</svg>\n')


def square(part, cloud=TEAL, water=BLUE, background=None, corner=0):
    """The mark in the middle of a square, `part` of it wide."""
    scale = FRAME * part / (RIGHT - LEFT)
    down = (FRAME - (TOP + BOTTOM) * scale) / 2
    back = f'<rect width="{FRAME}" height="{FRAME}" rx="{corner}" fill="{background}"/>' if background else ''
    return picture(FRAME, FRAME, f'{back}<g transform="translate({n(FRAME / 2)} {n(down)}) scale({scale:.4f})">{mark(cloud, water)}</g>')


def wordmark(local, sky, size=60, spacing=0.1, height=112, gap=26):
    """The mark and LOCALSKY beside it, as in the app and on localsky.io."""
    from fontTools.pens.svgPathPen import SVGPathPen
    from fontTools.pens.transformPen import TransformPen
    from fontTools.ttLib import TTFont
    font = TTFont(REPO / 'docs/src/theme/fonts/dm-sans-bold.ttf')
    glyphs, names, unit = font.getGlyphSet(), font.getBestCmap(), size / font['head'].unitsPerEm
    scale = height / (BOTTOM - TOP)
    x = (RIGHT - LEFT) * scale + gap
    baseline = height / 2 + font['OS/2'].sCapHeight * unit / 2
    paths = []
    for text in ('LOCAL', 'SKY'):
        pen = SVGPathPen(glyphs, ntos=lambda v: f'{v:.2f}'.rstrip('0').rstrip('.'))
        for letter in text:
            glyph = glyphs[names[ord(letter)]]
            glyph.draw(TransformPen(pen, (unit, 0, 0, -unit, x, baseline)))
            x += glyph.width * unit + size * spacing
        paths.append(pen.getCommands())
    return picture(round(x - size * spacing), height,
                   f'<g transform="scale({scale:.5f}) translate({n(-LEFT)} {n(-TOP)})">{mark(TEAL, BLUE)}</g>'
                   f'<path fill="{local}" d="{paths[0]}"/><path fill="{sky}" d="{paths[1]}"/>')


def main():
    files = {
        PUBLIC / 'brand-mark.svg': square(0.82),
        REPO / 'docs/theme/favicon.svg': square(0.82),
        PUBLIC / 'favicon.svg': square(0.76, background=NIGHT, corner=68),
        PUBLIC / 'apple-touch-icon.svg': square(0.76, background=NIGHT, corner=68),
        # Android crops this one to its own shape.
        PUBLIC / 'icons/maskable-source.svg': square(0.56, background=NIGHT),
        # Android paints this one in a single color.
        PUBLIC / 'icons/notification-badge.svg': square(0.88, WHITE, WHITE),
        HERE / 'wordmark-light.svg': wordmark('#182c2b', '#126089'),
        HERE / 'wordmark-dark.svg': wordmark('#e4e8e1', '#7fbfe6'),
    }
    for path, text in files.items():
        path.write_text(text, encoding='utf-8', newline='\n')
        print(path.relative_to(REPO).as_posix(), len(text))


if __name__ == '__main__':
    main()
