#!/usr/bin/env python3
"""trust.py GAMEDIR WORK NAMES.toml JUDGED...: do sureness and agreement
between two runs pick out the misleading names? And token F1, by arm."""
import sys
import score as sc
T = sc.T
from trust_util import f1
rows = []
for a in ("c", "as", "asw", "asn", "asnT", "asnr"):
    f = [f1(sc.S[a + r, k][2], T[int(k, 16)]["name"]) if (a + r, k) in sc.S else 0 for r in "12" for k in sc.fns]
    print(f"{a:5} token F1 {sum(f)/len(f):.2f}", end="  ")
    for k in sc.fns:
        for r, o in ("12", "21"):
            if (a + r, k) not in sc.S:
                continue
            s = sc.S[a + r, k]
            rows.append((a, k, s[0], s[1], float(sc.arms[a + r][k].get("sure") or 0), f1(s[2], sc.S[a + o, k][2]) if (a + o, k) in sc.S else 0))
print()
def line(t, keep):
    g = sum(r[2] >= 2 for r in rows)
    m = lambda R: sum(r[3] >= .5 for r in R) / max(len(R), 1)
    w = lambda R: sum(r[2] < 2 for r in R) / max(len(R), 1)
    print(f"{t:26} keeps {len(keep):4}/{len(rows)}  misleading {m(rows):.1%} -> {m(keep):.1%}  below 2 {w(rows):.1%} -> {w(keep):.1%}  useful kept {sum(r[2]>=2 for r in keep)/g:.0%}")
for c in (60, 70, 75, 80, 85, 90):
    line(f"sure >= {c}", [r for r in rows if r[4] >= c])
for c in (.34, .5, .67, 1):
    line(f"two runs agree, F1 >= {c}", [r for r in rows if r[5] >= c])
line("sure >= 80 and agree .5", [r for r in rows if r[4] >= 80 and r[5] >= .5])
bad = {}
for a, k, s, m, u, g in rows:
    if m >= .5:
        bad.setdefault(k, []).append((a, round(u), round(g, 1), sc.S[a + "1", k][2] if (a + "1", k) in sc.S else "-"))
for k, v in bad.items():
    print(T[int(k, 16)]["name"], len(v), v[:4])
