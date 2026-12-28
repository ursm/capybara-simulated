# The variable fonts of spec/variable_fonts_spec.rb, made from nothing but the numbers below (no other font's outlines or
# metrics are in them; they are under the repository's own licence), with fontTools (`pip install fonttools`):
#
#   python3 spec/fixtures/fonts/make_variable.py
#
# Each glyph is a box as wide as its advance, which one axis sets: at 1000 units an em, W and 0 are `wght` wide, D is
# 5 x `wdth`, S is 500 - 10 x `slnt`, I is 500 + 200 x `ital`, O is 5 x `opsz`, C is 500 + 3 x `TEST`; X and x are 500 at every
# instance, and Q is 500, another glyph of 800 from `wght` 600 on (GSUB's FeatureVariations). The line is 800 above and 200 below at the default and the light, 1000 and 300 at 900 (MVAR), x goes from 500 to
# 600 high and X from 700 to 800, and the underline from 50 thick, 100 below, to 100 and 150.
from pathlib import Path

from fontTools.designspaceLib import AxisDescriptor, DesignSpaceDocument, InstanceDescriptor, RuleDescriptor, SourceDescriptor
from fontTools.fontBuilder import FontBuilder
from fontTools.pens.ttGlyphPen import TTGlyphPen
from fontTools.varLib import build

HERE = Path(__file__).parent
AXES = {'wght': (100, 400, 900), 'wdth': (50, 100, 200), 'slnt': (-20, 0, 10), 'ital': (0, 0, 1), 'opsz': (8, 20, 144), 'TEST': (0, 0, 100)}
ADVANCES = {
    'W': ('wght', lambda v: v), 'zero': ('wght', lambda v: v), 'space': ('wght', lambda v: 100 + v / 4),
    'D': ('wdth', lambda v: 5 * v), 'S': ('slnt', lambda v: 500 - 10 * v), 'I': ('ital', lambda v: 500 + 200 * v),
    'O': ('opsz', lambda v: 5 * v), 'C': ('TEST', lambda v: 500 + 3 * v), 'X': None, 'x': None, 'Q': None, 'Q.wide': ('', lambda v: 800), '.notdef': None,
}
CHARACTERS = {ord(c): c for c in 'WDSIOCXxQ'} | {ord('0'): 'zero', ord(' '): 'space'}


def master(family, location):
    advance = {g: 500 if read is None else round(read[1](location.get(read[0], AXES.get(read[0], (0, 0))[1]))) for g, read in ADVANCES.items()}
    heavy = max(location.get('wght', 400) - 400, 0) / 500
    ascent, descent = round(800 + 200 * heavy), round(200 + 100 * heavy)

    def box(name):
        pen, (w, h) = TTGlyphPen(None), (advance[name], 500 if name == 'x' else 700)
        if name != 'space':
            for step, point in ((pen.moveTo, (0, 0)), (pen.lineTo, (0, h)), (pen.lineTo, (w, h)), (pen.lineTo, (w, 0))):
                step(point)
            pen.closePath()
        return pen.glyph()

    font = FontBuilder(1000, isTTF=True)
    font.setupGlyphOrder(['.notdef', *(g for g in ADVANCES if g != '.notdef')])
    font.setupCharacterMap(CHARACTERS)
    font.setupGlyf({g: box(g) for g in ADVANCES})
    font.setupHorizontalMetrics({g: (w, 0) for g, w in advance.items()})
    font.setupHorizontalHeader(ascent=ascent, descent=-descent, lineGap=0)
    font.setupNameTable({'familyName': family, 'styleName': 'Regular', 'uniqueFontIdentifier': family, 'fullName': f'{family} Regular', 'psName': f"{family.replace(' ', '')}-Regular", 'version': '1.0'})
    font.setupOS2(version=4, sTypoAscender=ascent, sTypoDescender=-descent, sTypoLineGap=0, usWinAscent=ascent, usWinDescent=descent, sxHeight=round(500 + 100 * heavy), sCapHeight=round(700 + 100 * heavy), usWeightClass=400, xAvgCharWidth=500, fsSelection=0x40)
    font.setupPost(underlinePosition=round(-100 - 50 * heavy), underlineThickness=round(50 + 50 * heavy))
    return font.font


# A font with a master at either end of each of its `axes`; `maps` are its avar table's, `instances` its named ones' weights.
def variable(family, axes, maps={}, instances={}):
    design = DesignSpaceDocument()
    for tag, (least, default, most) in axes.items():
        design.addAxis(AxisDescriptor(tag=tag, name=tag, minimum=least, default=default, maximum=most, map=maps.get(tag, [])))
    default = {axis.name: axis.map_forward(axis.default) for axis in design.axes}
    ends = [{axis.name: axis.map_forward(v)} for axis in design.axes for v in (axis.minimum, axis.maximum) if v != axis.default]
    for i, moved in enumerate([{}, *ends]):
        location = {**default, **moved}
        design.addSource(SourceDescriptor(name=f'master{i}', location=location, font=master(family, location), copyInfo=not moved))
    for name, weight in instances.items():
        design.addInstance(InstanceDescriptor(familyName=family, styleName=name, location={**default, 'wght': design.getAxis('wght').map_forward(weight)}))
    if 'wght' in axes:
        design.addRule(RuleDescriptor(name='wide', conditionSets=[[{'name': 'wght', 'minimum': 600, 'maximum': 900}]], subs=[('Q', 'Q.wide')]))
    return build(design)[0]


font = variable('Csim Variable', AXES)
font.save(HERE / 'variable.ttf')
del font['HVAR']
font.save(HERE / 'variable_no_hvar.ttf')
variable('Csim Limited', {'wght': (300, 400, 500)}).save(HERE / 'variable_limited.ttf')
variable('Csim Slanted', {'slnt': AXES['slnt']}).save(HERE / 'variable_slanted.ttf')
# (…an installed one, its `wght` 800 of design at 700)
bent = {'wght': [(100, 100), (400, 400), (700, 800), (900, 900)]}
variable('Csim Installed', AXES, bent, {'Regular': 400, 'Bold': 700, 'Black': 900}).save(HERE.parent.parent / 'fonts' / 'CsimInstalled.ttf')
