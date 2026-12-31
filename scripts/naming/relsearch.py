#!/usr/bin/env python3
"""relsearch.py ROM [WORD...]: words stored as letter distances: any offset,
bytes or halfwords, 1 to 4 apart, the alphabet as A-Z or in the orders given
by --order, in the ROM as it is and in its LZ77 blocks."""
import sys
import numpy as np
from fonts import lz77, pointers
a = sys.argv[1:]
orders = {"A-Z": "ABCDEFGHIJKLMNOPQRSTUVWXYZ"}
while "--order" in a:
    i = a.index("--order"); orders[a[i + 1]] = a[i + 1]; del a[i : i + 2]
rom = open(a[0], "rb").read()
words = a[1:] or "NINTENDO DIRECTOR PRODUCER PROGRAMMER PROGRAM DESIGN DESIGNER SOUND STAFF SPECIAL THANKS CONTINUE PRESENTED COPYRIGHT SELECT START".split()
bufs = [("rom", 0, np.frombuffer(rom, "u1"))] + [("lz77", o, np.frombuffer(bytes(d), "u1")) for o in pointers(rom) if (d := lz77(rom, o))]
print(len(bufs) - 1, "compressed blocks")
for nm, o, b in bufs:
    for on, od in orders.items():
        for w in words:
            if any(c not in od for c in w) or len(w) < 5:
                continue
            p = [od.index(c) for c in w]
            for step in (1, 2, 4):
                n = len(b) - step * (len(w) - 1)
                if n <= 0:
                    continue
                for sc in (1, 2):
                    ix = None
                    for i in range(1, len(w)):
                        d = ((p[i] - p[0]) * sc) & 255
                        if ix is None:
                            ix = np.nonzero((b[step : step + n] - b[:n]) == d)[0]
                        else:
                            ix = ix[(b[ix + i * step] - b[ix]) == d]
                        if not len(ix):
                            break
                    for x in ix[:6]:
                        print(f"{w:12} {nm} {o:#x}+{x:#x} step {step} scale {sc} A={int(b[x]) - p[0]*sc:#x} order {on[:8]}")
