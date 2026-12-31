#!/usr/bin/env python3
"""score_more.py KEY.json JUDGED...: arms of a judge key by score, with paired differences."""
import json, random, sys
from collections import defaultdict
key = json.load(open(sys.argv[1])); J = defaultdict(list); pair = []
for f in [x for x in sys.argv[2:] if x.endswith('.jsonl')]:
    for l in open(f):
        if l.startswith("{"):
            r = json.loads(l); k = r["id"][2:] if r["id"].startswith("f_") else r["id"]
            for c, v in r["scores"].items():
                J[k, c].append(v)
S = {(a, k): (sum(x[0] for x in J[k, c]) / len(J[k, c]), sum(x[1] for x in J[k, c]) / len(J[k, c]), n) for k, v in key.items() for c, (n, As) in v.items() for a in As if (k, c) in J}
x = [(v[0][0], v[1][0]) for v in J.values() if len(v) == 2]
O = sum((a - b) ** 2 for a, b in x) / len(x); E = sum((a - b) ** 2 for a, _ in x for _, b in x) / len(x) ** 2
print(f"kappa {1-O/E:.2f} on {len(x)}")
r = random.Random(1)
groups = {"all": list(key)}
for k in key:
    if ":" in k:
        groups.setdefault(k.split(":")[0], []).append(k)
if "--by" in sys.argv:
    n = int(sys.argv[sys.argv.index("--by") + 1])
    for i, k in enumerate(json.load(open(sys.argv[1]))):
        groups.setdefault(f"stretch {i // n + 1}", []).append(k)
arms = sorted({a for a, _ in S})
for g, ks in groups.items():
    print("--", g, len(ks))
    for a in arms:
        s = [S[a, k] for k in ks if (a, k) in S]
        print(f"{a:7} named {len(s):3} mean(all) {sum(x[0] for x in s)/len(ks):.2f} >=2 {sum(x[0]>=2 for x in s)/len(ks):.0%} misleading {sum(x[1]>=.5 for x in s)/max(1,len(s)):.0%}")
    base = {a.rstrip("12345678") for a in arms}
    M = lambda b, k: S.get((b[1:], k), (0,))[0] if b[0] == "=" else sum(S.get((a, k), (0,))[0] for a in arms if a.rstrip("12345678") == b) / sum(a.rstrip("12345678") == b for a in arms)
    for p, q in (("pass", "none"), ("true", "none"), ("asn", "c"), ("human", "none"), ("=asn9", "=c9"), ("=asn9", "=c1"), ("t", "c"), ("t", "asn"), ("asn", "ref"), ("=c1", "=c9")):
        P = p.lstrip("=") in (arms if p[0] == "=" else base); Q = q.lstrip("=") in (arms if q[0] == "=" else base)
        if P and Q:
            d = [M(p, k) - M(q, k) for k in ks]
            bs = sorted(sum(r.choice(d) for _ in d) / len(d) for _ in range(4000))
            print(f"   {p} minus {q}: {sum(d)/len(d):+.2f} [{bs[100]:+.2f},{bs[3900]:+.2f}]")
