# The font of spec/font_size_adjust_spec.rb whose heights are in its glyphs alone, made from nothing but the numbers below (under
# the repository's own licence, as make_variable.py's), with fontTools (`pip install fonttools`):
#
#   python3 spec/fixtures/fonts/make_unmeasured.py
#
# 1000 units an em: `X` 500 wide, `x` 400 high, `H` 600 high, `0` 400 wide and `水` 800 wide, and no `sxHeight` or `sCapHeight`.
from pathlib import Path

from fontTools.fontBuilder import FontBuilder
from fontTools.pens.ttGlyphPen import TTGlyphPen


def box(width, height):
    pen = TTGlyphPen(None)
    pen.moveTo((0, 0))
    for point in ((0, height), (width, height), (width, 0)):
        pen.lineTo(point)
    pen.closePath()
    return pen.glyph()


SIZES = {'.notdef': (500, 700), 'X': (500, 700), 'x': (500, 400), 'H': (500, 600), 'zero': (400, 700), 'water': (800, 800)}

font = FontBuilder(1000, isTTF=True)
font.setupGlyphOrder(list(SIZES))
font.setupCharacterMap({ord('X'): 'X', ord('x'): 'x', ord('H'): 'H', ord('0'): 'zero', ord('水'): 'water'})
font.setupGlyf({name: box(*size) for name, size in SIZES.items()})
font.setupHorizontalMetrics({name: (width, 0) for name, (width, _) in SIZES.items()})
font.setupHorizontalHeader(ascent=800, descent=-200)
font.setupNameTable({'familyName': 'Csim Unmeasured', 'styleName': 'Regular', 'uniqueFontIdentifier': 'Csim Unmeasured', 'fullName': 'Csim Unmeasured Regular', 'psName': 'CsimUnmeasured-Regular', 'version': '1.0'})
font.setupOS2(version=1, sTypoAscender=800, sTypoDescender=-200, usWinAscent=800, usWinDescent=200)
font.setupPost()
font.font.save(Path(__file__).parent / 'unmeasured.ttf')
