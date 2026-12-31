#!/usr/bin/env python3
"""windows.py CONFIG GAMEDIR LO HI N SIZE PICK: N random stretches of SIZE
neighbouring functions between LO and HI, and PICK of each to be judged
(functions of 6 printed lines or more)."""
import random, sys
from evidence import Game
c, gd, lo, hi, n, size, pick = sys.argv[1:]
g = Game(c)
ks = sorted(k for k in g.dump if int(lo, 0) <= k < int(hi, 0) and k not in g.anchors)
r = random.Random(20261231)
starts = sorted(r.sample(range(0, len(ks) - int(size), int(size)), int(n)))
s = []
for i, a in enumerate(starts):
    w = ks[a : a + int(size)]
    open(f"{gd}/w{i}", "w").write(" ".join(f"{k:08x}" for k in w))
    big = [k for k in w if g.dump[k].count("\n") >= 6]
    p = sorted(r.sample(big, min(int(pick), len(big))))
    s += p
    print(i, f"{w[0]:08x}-{w[-1]:08x}", len(big), "big enough;", sum(len(g.dump[k]) for k in w), "characters")
open(f"{gd}/s", "w").write(" ".join(f"{k:08x}" for k in s))
