#!/usr/bin/env python3
"""spot.py (GAMEDIR WORK KEY JUDGED,...)...: over games together, do sureness
and two runs agreeing pick out the misleading names? Batch arms only."""
import glob, json, re, sys
R = []
from trust_util import f1
a = sys.argv[1:]
for gd, work, kf, jf in zip(a[::4], a[1::4], a[2::4], a[3::4]):
    key = json.load(open(kf)); K = json.load(open(f"{gd}/key.json")); J, sure = {}, {}
    for f in jf.split(","):
        for l in open(f):
            if l.startswith("{"):
                r = json.loads(l)
                for c, v in r["scores"].items():
                    J.setdefault((r["id"][2:], c), []).append(v)
    for d, (arm, rep, b) in K.items():
        try:
            for l in open(f"{work}/{d}/out.jsonl"):
                if l.startswith("{"):
                    x = json.loads(l)
                    sure[str(x.get("id"))[2:], arm + rep] = float(x.get("sure") or 0)
        except FileNotFoundError:
            pass
    for k, v in key.items():
        n = {A: (x[0], J[k, c]) for c, x in v.items() for A in x[1] if (k, c) in J}
        for A, (nm, s) in n.items():
            if A[-1] in "12" and (k, A) in sure:
                o = A[:-1] + ("2" if A[-1] == "1" else "1")
                if any(key and o == A2 for A2 in {z[0] + z[1] for z in K.values()}):
                    R.append((gd[-2:].strip("/"), A[:-1], sum(x[0] for x in s) / len(s), sum(x[1] for x in s) / len(s) >= .5, sure[k, A], f1(nm, n[o][0]) if o in n else 0))
def show(t, keep, R):
    m = lambda x: sum(r[3] for r in x) / max(1, len(x)); u = sum(r[2] >= 2 for r in R)
    print(f"  {t:24} keeps {len(keep)/len(R):4.0%}, misleading {m(R):.1%} -> {m(keep):.1%}, useful kept {sum(r[2]>=2 for r in keep)/u:.0%}")
for g in sorted({r[0] for r in R}) + ["all"]:
    S = [r for r in R if g in (r[0], "all")]
    print(g, len(S), "names,", sum(r[3] for r in S), "misleading")
    for c in (60, 70, 75, 80, 85):
        show(f"sure >= {c}", [r for r in S if r[4] >= c], S)
    for c in (.5, 1):
        show(f"two runs agree >= {c}", [r for r in S if r[5] >= c], S)
    show("sure 70 and agree .5", [r for r in S if r[4] >= 70 and r[5] >= .5], S)
