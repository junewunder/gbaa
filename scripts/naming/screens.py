#!/usr/bin/env python3
"""screens.py ROM ORDER BASE [--out FILE] [--min N]: text kept as screens of tile
numbers (halfwords, 32 to a row, 10 bits of tile) in LZ77 blocks. ORDER is
the font's letters in tile order, `_` for a tile that's blank; BASE the first's
number. A tile whose glyph is the lower half of a letter reads as nothing."""
import json, re, struct, sys
from fonts import lz77, pointers
a = sys.argv[1:]
opt = lambda n, d=None: a[a.index(n) + 1] if n in a else d
rom = open(a[0], "rb").read()
T = {int(a[2], 0) + i: c for i, c in enumerate(a[1]) if c != "_"}
found = []
for o in pointers(rom):
    d = lz77(rom, o)
    if not d or len(d) % 2:
        continue
    h = [x & 1023 for x in struct.unpack(f"<{len(d)//2}H", d)]
    rows = ["".join(T.get(x, " ") for x in h[i : i + 32]) for i in range(0, len(h), 32)]
    w = [x for r in rows for x in re.findall(r"[A-Z][A-Z.'&]{3,}", r)]
    odd = sum(x not in T and x != 0 for x in h) / len(h)
    if len(w) >= int(opt("--min", "3")) and odd < .5:
        found.append(dict(at=hex(0x08000000 + o), odd=round(odd, 2), lines=[re.sub(r" {2,}", "  ", r.strip()) for r in rows if r.strip()]))
json.dump(found, open(opt("--out", "/dev/stdout"), "w"), indent=1)
print(len(found), "screens")
