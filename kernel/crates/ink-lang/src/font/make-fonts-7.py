# A crafted font for a joiner beside a letter: Arabic beh (U+0628) with
# its joined forms, ZWJ (U+200D) and space. Each glyph a 500-unit box
# advancing 600, but beh.fina advancing 700: a ZWJ before beh turns it
# final, which glyph-metrics' kern must not count as kerning. Written to
# testdata/.
# test: not rerun (needs fontTools)
#   uv run --with fonttools python3 make-fonts-7.py
from pathlib import Path
from fontTools.fontBuilder import FontBuilder
from fontTools.pens.ttGlyphPen import TTGlyphPen
from fontTools.feaLib.builder import addOpenTypeFeaturesFromString
out = Path(__file__).parent / 'testdata'
names = ['.notdef', 'space', 'zwj', 'beh', 'beh.init', 'beh.medi', 'beh.fina']
fb = FontBuilder(1000, isTTF=True)
fb.setupGlyphOrder(names)
fb.setupCharacterMap({32: 'space', 0x200d: 'zwj', 0x628: 'beh'})
gs = {}
for n in names:
    p = TTGlyphPen(None)
    p.moveTo((0, 0)); p.lineTo((500, 0)); p.lineTo((500, 500)); p.lineTo((0, 500)); p.closePath()
    gs[n] = p.glyph()
fb.setupGlyf(gs)
fb.setupHorizontalMetrics({n: (700 if n == 'beh.fina' else 600, 0) for n in names})
fb.setupHorizontalHeader(ascent=1000, descent=-500)
fb.setupOS2(sTypoAscender=1000, sTypoDescender=-500, sCapHeight=500)
fb.setupNameTable({'familyName': 'Joining7', 'styleName': 'Regular', 'uniqueFontIdentifier': 'joining', 'fullName': 'joining', 'psName': 'joining'})
fb.setupPost(); fb.setupMaxp()
addOpenTypeFeaturesFromString(fb.font, 'languagesystem DFLT dflt; languagesystem arab dflt;\n'
    'feature init { sub beh by beh.init; } init;\n'
    'feature medi { sub beh by beh.medi; } medi;\n'
    'feature fina { sub beh by beh.fina; } fina;\n')
fb.font.save(out / 'joining.ttf')
