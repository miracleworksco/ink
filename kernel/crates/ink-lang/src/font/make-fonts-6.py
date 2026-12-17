# A crafted font for lines of both directions and of two scripts: Latin
# a b, digits 1 2, Hebrew alef bet (U+05D0, U+05D1), Arabic alef beh teh
# (U+0627, U+0628, U+062A) with their joined forms (init, medi, fina),
# Arabic-Indic one two (U+0661, U+0662), space and ( ) [ ], the Hebrew
# point sheva (U+05B0, a combining mark), the angle brackets U+3008 U+3009
# (not U+2329 U+232A, and no rtlm: mirroring is the cmap's), and the
# copyright sign U+00A9, an Extended_Pictographic character that follows
# ZWJ into the grapheme of the character before it. Each glyph a 500-unit
# box advancing 600. Written to testdata/; font/tests.rs reads its glyphs
# in this order.
# test: not rerun (needs fontTools)
#   uv run --with fonttools python3 make-fonts-6.py
from pathlib import Path
from fontTools.fontBuilder import FontBuilder
from fontTools.pens.ttGlyphPen import TTGlyphPen
from fontTools.feaLib.builder import addOpenTypeFeaturesFromString
out = Path(__file__).parent / 'testdata'
cmap = {32: 'space', 40: 'parenleft', 41: 'parenright', 91: 'bracketleft', 93: 'bracketright', 49: 'one', 50: 'two',
        97: 'a', 98: 'b', 0x5d0: 'he.alef', 0x5d1: 'he.bet', 0x627: 'alef', 0x628: 'beh', 0x62a: 'teh',
        0x661: 'ar.one', 0x662: 'ar.two'}
later = {0x5b0: 'he.sheva', 0x3008: 'angleleft', 0x3009: 'angleright', 0xa9: 'copyright'}
names = ['.notdef'] + list(cmap.values()) + ['alef.fina', 'beh.init', 'beh.medi', 'beh.fina', 'teh.init', 'teh.medi', 'teh.fina'] + list(later.values())
cmap |= later
fb = FontBuilder(1000, isTTF=True)
fb.setupGlyphOrder(names)
fb.setupCharacterMap(cmap)
gs = {}
for n in names:
    p = TTGlyphPen(None)
    p.moveTo((0, 0)); p.lineTo((500, 0)); p.lineTo((500, 500)); p.lineTo((0, 500)); p.closePath()
    gs[n] = p.glyph()
fb.setupGlyf(gs)
fb.setupHorizontalMetrics({n: (600, 0) for n in names})
fb.setupHorizontalHeader(ascent=1000, descent=-500)
fb.setupOS2(sTypoAscender=1000, sTypoDescender=-500, sCapHeight=500)
fb.setupNameTable({'familyName': 'Bidi6', 'styleName': 'Regular', 'uniqueFontIdentifier': 'bidi', 'fullName': 'bidi', 'psName': 'bidi'})
fb.setupPost(); fb.setupMaxp()
addOpenTypeFeaturesFromString(fb.font, 'languagesystem DFLT dflt; languagesystem arab dflt;\n'
    'feature init { sub beh by beh.init; sub teh by teh.init; } init;\n'
    'feature medi { sub beh by beh.medi; sub teh by teh.medi; } medi;\n'
    'feature fina { sub alef by alef.fina; sub beh by beh.fina; sub teh by teh.fina; } fina;\n')
fb.font.save(out / 'bidi.ttf')
