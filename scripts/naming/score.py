#!/usr/bin/env python3
"""score.py GAMEDIR WORK NAMES.toml JUDGED...: arms by the judges' scores."""
import json, random, re, sys
gd, work, nt, *jf = sys.argv[1:]
sys.argv = sys.argv[:4]
sys.path.insert(0, __file__.rsplit("/", 1)[0])
from table import arms, T
key = json.load(open(f"{gd}/judge-key.json"))
J = {}
for f in jf:
    for l in open(f):
        if l.strip().startswith("{"):
            r = json.loads(l)
            for c, v in r["scores"].items():
                J.setdefault((r["id"][2:], c), []).append(v)
S = {}   # (arm, fn) -> (mean score, mean misleads)
A, B = [], []
for (k, c), v in J.items():
    if c not in key[k]:
        continue
    if len(v) == 2:
        A.append(v[0]); B.append(v[1])
    for a in key[k][c][1]:
        S[a, k] = (sum(x[0] for x in v) / len(v), sum(x[1] for x in v) / len(v), key[k][c][0])
def kappa(x, y, n):
    O = sum((a - b) ** 2 for a, b in zip(x, y)) / len(x)
    E = sum((a - b) ** 2 for a in x for b in y) / len(x) ** 2
    return 1 - O / E if E else 1
fns = list(key)
names = sorted({a for a, _ in S})
if __name__ == "__main__":
    print(f"{len(A)} names rated twice: weighted kappa {kappa([a[0] for a in A], [b[0] for b in B], 4):.2f}; misleading {kappa([a[1] for a in A], [b[1] for b in B], 2):.2f}")
    r = random.Random(1)
    base = {k: (S.get(("c1", k), (0,))[0] + S.get(("c2", k), (0,))[0]) / 2 for k in fns}
    print(f"{'arm':8} {'n':>3} {'named':>5} {'mean(all)':>9} {'mean(named)':>11} {'>=2':>5} {'=3':>5} {'mislead':>7}  vs code only")
    for a in names:
        ks = fns
        if a == "c9":
            ks = [k for k in open(f"{gd}/s").read().split()[:10] if k in key]
        g = [S[a, k] for k in ks if (a, k) in S]
        d = [S.get((a, k), (0,))[0] - base[k] for k in ks]
        bs = sorted(sum(r.choice(d) for _ in d) / len(d) for _ in range(4000))
        print(f"{a:8} {len(ks):3} {len(g):5} {sum(x[0] for x in g)/len(ks):9.2f} {sum(x[0] for x in g)/max(len(g),1):11.2f} {sum(x[0]>=2 for x in g)/len(ks):5.0%} {sum(x[0]==3 for x in g)/len(ks):5.0%} {sum(x[1]>=.5 for x in g)/max(len(g),1):7.0%}  {sum(d)/len(d):+.2f} [{bs[100]:+.2f},{bs[3900]:+.2f}]")
