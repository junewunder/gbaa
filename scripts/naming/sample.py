#!/usr/bin/env python3
"""sample.py NAMES.toml CONFIG.json OUTDIR N: N game functions, a third each small, middle, large."""
import json, random, re, sys, tomllib
sys.path.insert(0, __file__.rsplit("/", 1)[0])
from evidence import Game
T = {int(k, 16): v for k, v in tomllib.load(open(sys.argv[1], "rb"))["functions"].items()}
g = Game(sys.argv[2])
LIB = re.compile(r"^(tonc_|mm_|crt|gba_crt|lib|.*\.o$|mem|init\.c|impure|interrupt\.c|input\.c|freer?|m?alloc|callocr?|mallocr|mlock|syscall|Compress|IntrWait|ArcTan|rand|str|errno|getreent|malignr)")
pool = [k for k in g.dump if k in T and k not in g.anchors and T[k].get("size") and not LIB.match(T[k].get("file", "?")) and T[k]["name"] not in ("main", "onMusicEvent")]
pool.sort(key=lambda k: (T[k]["size"], k))
n, r = int(sys.argv[4]), random.Random(20261231)
out = []
for i in range(3):
    b = pool[len(pool) * i // 3 : len(pool) * (i + 1) // 3]
    out += r.sample(b, min(len(b), n // 3 + (i < n % 3)))
r.shuffle(out)
rest = [k for k in g.dump if k not in out and k not in g.anchors]
r.shuffle(rest)
w = lambda f, ks: open(f"{sys.argv[3]}/{f}", "w").write("\n".join(f"{k:08x}" for k in ks) + "\n")
half = len(out) // 2
w("s1", out[:half]); w("s2", out[half:])
m = max(1, -(-len(rest) // 48))
for i in range(m):
    w(f"x{i+1}", rest[i::m])
print(len(pool), "game functions,", len(out), "sampled,", len(rest), "others in", m)
