# Unicode 16.0.0's bidi conformance cases, as one paragraph's lines, written
# to conformance.txt for font/tests.rs: from BidiCharacterTest.txt every
# tenth line without explicit embeddings, overrides or isolates and every
# line with them; from BidiTest.txt (classes, each set as a character of
# its class) every hundredth line and every line of ten or more. Its first
# line names the characters, each line after: the paragraph's level given
# (0, 1, or 2 for P2-P3's), the text as one character each (! for the
# first named, then on in ASCII), each character's level (0 for level 0,
# then on in Unicode; x where X9 removes it) and the order they are seen
# in (0 for the first, then on in Unicode).
# test: not rerun (reads unicode.org); `--all` writes every line
#   python3 conformance.py > conformance.txt
import sys, urllib.request
UCD = "https://www.unicode.org/Public/16.0.0/ucd/"
plain_every, classed_every = (1, 1) if "--all" in sys.argv else (10, 100)
get = lambda f: urllib.request.urlopen(UCD + f).read().decode().splitlines()
cls = {}
for line in get("extracted/DerivedBidiClass.txt"):
    line = line.split("#")[0].strip()
    if line:
        cps, c = [f.strip() for f in line.split(";")]
        lo, _, hi = cps.partition("..")
        for cp in range(int(lo, 16), int(hi or lo, 16) + 1):
            cls[cp] = c
X = {"LRE", "LRO", "RLE", "RLO", "PDF", "LRI", "RLI", "FSI", "PDI"}
cases = []
plain = []
for line in get("BidiCharacterTest.txt"):
    line = line.split("#")[0].strip()
    if line:
        f = line.split(";")
        cps = [int(x, 16) for x in f[0].split()]
        case = (cps, f[1], f[3].split(), [int(x) for x in f[4].split()])
        if "B" in {cls.get(c) for c in cps}:
            continue
        (cases if X & {cls.get(c) for c in cps} else plain).append(case)
cases = plain[::plain_every] + cases
ONE = {"L": 0x61, "R": 0x5D0, "AL": 0x627, "EN": 0x31, "ES": 0x2B, "ET": 0x25, "AN": 0x661, "CS": 0x2C, "NSM": 0x300, "BN": 0xAD,
       "B": 0x2029, "S": 0x9, "WS": 0x20, "ON": 0x21, "LRE": 0x202A, "RLE": 0x202B, "PDF": 0x202C, "LRO": 0x202D, "RLO": 0x202E,
       "LRI": 0x2066, "RLI": 0x2067, "FSI": 0x2068, "PDI": 0x2069}
seen = 0
for line in get("BidiTest.txt"):
    line = line.split("#")[0].strip()
    if line.startswith("@Levels:"):
        levels = line.split(":")[1].split()
    elif line.startswith("@Reorder:"):
        order = [int(x) for x in line.split(":")[1].split()]
    elif line and not line.startswith("@"):
        ks, bits = line.split(";")
        ks = ks.split()
        if seen % classed_every == 0 or len(ks) >= 10:
            cases += [([ONE[k] for k in ks], p, levels, order) for b, p in [(1, "2"), (2, "0"), (4, "1")] if int(bits, 16) & b]
        seen += 1
names = sorted({c for cps, *_ in cases for c in cps})
print(" ".join(f"{c:04X}" for c in names))
for cps, para, levels, order in cases:
    text = "".join(chr(0x21 + names.index(c)) for c in cps)
    # A line of no character seen ends at its levels, with no space after.
    print(" ".join([para, text, "".join("x" if l == "x" else chr(0x30 + int(l)) for l in levels), "".join(chr(0x30 + i) for i in order)]).rstrip())
