# The colour font of spec/colour_fonts_spec.rb, made from nothing but the numbers below (under the repository's own licence, as
# make_variable.py's), with fontTools (`pip install fonttools`):
#
#   python3 spec/fixtures/fonts/make_colour.py
#
# Each glyph is 1000 units wide, of 1000 an em, on the baseline and 800 high but where it is said, in the palette red, lime,
# blue, half-clear black — and in the other palette yellow, cyan, magenta, white. colour_schemes.ttf is it with that one marked
# as for a dark background, and a third for a light one, of half as bright a red, lime and blue.
from pathlib import Path

from fontTools.colorLib.builder import ColorPaletteType, buildCOLR, buildCPAL
from fontTools.fontBuilder import FontBuilder
from fontTools.pens.ttGlyphPen import TTGlyphPen
from fontTools.ttLib.tables import otTables as ot

RED, LIME, BLUE, SHADE, TEXT = 0, 1, 2, 3, 0xFFFF


def box(l, b, r, t):
    pen = TTGlyphPen(None)
    pen.moveTo((l, b))
    for point in ((l, t), (r, t), (r, b)):
        pen.lineTo(point)
    pen.closePath()
    return pen.glyph()


def solid(index, alpha=1.0):
    return {'Format': ot.PaintFormat.PaintSolid, 'PaletteIndex': index, 'Alpha': alpha}


def glyph(name, paint):
    return {'Format': ot.PaintFormat.PaintGlyph, 'Glyph': name, 'Paint': paint}


def line(extend='pad', *stops):
    return {'Extend': extend, 'ColorStop': [{'StopOffset': at, 'PaletteIndex': index, 'Alpha': 1.0} for at, index in stops]}


def clipped(depth, paint):
    return glyph('whole', clipped(depth - 1, paint)) if depth else paint


ENDS = line('pad', (0, RED), (1, BLUE))
OUTLINES = {
    '.notdef': box(0, 0, 1000, 800), 'space': TTGlyphPen(None).glyph(), 'whole': box(0, 0, 1000, 800), 'left': box(0, 0, 500, 800), 'low': box(0, 0, 1000, 400), 'corner': box(0, 0, 200, 200),
    **{c: box(0, 0, 1000, 800) for c in 'LMABCDEFGHNPQSX'},
}
PAINTS = {
    # Version 0: red, its left half in the text's colour; and M red alone, its lower half in half-clear black.
    'L': [('whole', RED), ('left', TEXT)],
    'M': [('whole', RED), ('low', SHADE)],
    # Version 1: a gradient along the line, one from the middle out, and one about it from the right, counter-clockwise.
    'A': glyph('whole', {'Format': ot.PaintFormat.PaintLinearGradient, 'ColorLine': ENDS, 'x0': 0, 'y0': 0, 'x1': 1000, 'y1': 0, 'x2': 0, 'y2': 1000}),
    'B': glyph('whole', {'Format': ot.PaintFormat.PaintRadialGradient, 'ColorLine': ENDS, 'x0': 500, 'y0': 400, 'r0': 0, 'x1': 500, 'y1': 400, 'r1': 400}),
    'C': glyph('whole', {'Format': ot.PaintFormat.PaintSweepGradient, 'ColorLine': line('pad', (0, RED), (0.25, RED), (0.25, LIME), (0.5, LIME), (0.5, BLUE), (1, BLUE)), 'centerX': 500, 'centerY': 400, 'startAngle': 0, 'endAngle': 360}),
    # The small corner box moved to the top right; blue where the lower half meets the left one; the text's colour, half clear.
    'D': {'Format': ot.PaintFormat.PaintTranslate, 'Paint': glyph('corner', solid(LIME)), 'dx': 800, 'dy': 600},
    'E': {'Format': ot.PaintFormat.PaintComposite, 'SourcePaint': glyph('low', solid(BLUE)), 'CompositeMode': 'src_in', 'BackdropPaint': glyph('left', solid(RED))},
    'F': glyph('whole', solid(TEXT, 0.5)),
    # Two paintings one over another, the second H's own; and a clip box that leaves the middle of it.
    'G': {'Format': ot.PaintFormat.PaintColrLayers, 'Layers': [glyph('whole', solid(LIME)), {'Format': ot.PaintFormat.PaintColrGlyph, 'Glyph': 'H'}]},
    'H': glyph('whole', solid(BLUE)),
    # Half out of its cell, over the next one.
    'S': {'Format': ot.PaintFormat.PaintTranslate, 'Paint': glyph('whole', solid(LIME)), 'dx': 500, 'dy': 0},
    # Clips in one another, a few and many; and what is painted twice in what is painted twice, and so on, below.
    'N': clipped(4, solid(BLUE)),
    'P': clipped(20, solid(BLUE)),
    'Q': {'Format': ot.PaintFormat.PaintColrLayers, 'Layers': [solid(RED), solid(RED)]},
}

font = FontBuilder(1000, isTTF=True)
font.setupGlyphOrder(list(OUTLINES))
font.setupCharacterMap({ord(c): c for c in 'LMABCDEFGHNPQSX'} | {ord(' '): 'space'})
font.setupGlyf(OUTLINES)
font.setupHorizontalMetrics({name: (1000, 0) for name in OUTLINES})
font.setupHorizontalHeader(ascent=800, descent=-200)
font.setupNameTable({'familyName': 'Csim Colour', 'styleName': 'Regular', 'uniqueFontIdentifier': 'Csim Colour', 'fullName': 'Csim Colour Regular', 'psName': 'CsimColour-Regular', 'version': '1.0'})
font.setupOS2(sTypoAscender=800, sTypoDescender=-200, usWinAscent=800, usWinDescent=200, sxHeight=500, sCapHeight=800)
font.setupPost()
font.font['COLR'] = buildCOLR(PAINTS, clipBoxes={'H': (250, 0, 750, 800)})


# (…the builder shares no layers so: each pair of them is of the pair after it)
def pair(first):
    paint = ot.Paint()
    paint.Format, paint.NumLayers, paint.FirstLayerIndex = ot.PaintFormat.PaintColrLayers, 2, first
    return paint


table = font.font['COLR'].table
twice = next(record.Paint for record in table.BaseGlyphList.BaseGlyphPaintRecord if record.BaseGlyph == 'Q')
leaves, layers = twice.FirstLayerIndex, table.LayerList.Paint
twice.FirstLayerIndex = len(layers)
layers += [pair(len(layers) + 2 * (level + 1)) for level in range(19) for _ in range(2)] + layers[leaves:leaves + 2]
table.LayerList.LayerCount = len(layers)
PALETTES = [
    [(1, 0, 0, 1), (0, 1, 0, 1), (0, 0, 1, 1), (0, 0, 0, 0.5)],
    [(1, 1, 0, 1), (0, 1, 1, 1), (1, 0, 1, 1), (1, 1, 1, 1)],
    [(0.5, 0, 0, 1), (0, 0.5, 0, 1), (0, 0, 0.5, 1), (1, 1, 1, 1)],
]
font.font['CPAL'] = buildCPAL(PALETTES[:2])
font.font.save(Path(__file__).parent / 'colour.ttf')
types = [ColorPaletteType(0), ColorPaletteType.USABLE_WITH_DARK_BACKGROUND, ColorPaletteType.USABLE_WITH_LIGHT_BACKGROUND]
font.font['CPAL'] = buildCPAL(PALETTES, paletteTypes=types)
font.font.save(Path(__file__).parent / 'colour_schemes.ttf')
