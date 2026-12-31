#!/usr/bin/env python3
"""rounds.py ROOT FIRST SECOND [CONTROL] PROGRAM..: what a second round adds,
breaks and puts right, over the whole program. Folders end in `/`."""
import collections, glob, json, os, sys
from score import Program, line, mean, pct

root, *rest = sys.argv[1:]
dirs = [a for a in rest if a.endswith("/")]
total, rows = collections.Counter(), collections.defaultdict(list)


def names(p, k):
    """A claim's key by the true struct it is about, so two docs compare."""
    if k[0] in ("field", "size", "target") or k[0] == "sign" and isinstance(k[1], str) and k[1] in p.doc.structs:
        return (k[0], p.to.get(k[1], "?" + k[1])) + k[2:]
    return k


for n in [a for a in rest if not a.endswith("/")]:
    p = Program(root, n)
    for f in sorted(glob.glob(f"{dirs[1]}{n}.*.json")):
        got = []
        for d in dirs:
            r = p.score(json.load(open(d + os.path.basename(f))))
            got.append((r, dict(p.acc), {names(p, k): v[1] for k, v in p.claims.items()}, set(p.to.values())))
            rows[d].append(r)
        (r1, a1, c1, _), (r2, a2, c2, _) = got[:2]
        c = collections.Counter()
        c["accesses"] = len(a1)
        c["right before"] = sum(v == "right" for v in a1.values())
        c["added"] = sum(a1[k] != "right" and a2[k] == "right" for k in a1)
        c["broken"] = sum(a1[k] == "right" and a2[k] != "right" for k in a1)
        bad = {k for k, v in c1.items() if v == "wrong"}
        c["claims right added"] = sum(v == "right" and c1.get(k) != "right" for k, v in c2.items())
        c["claims broken"] = sum(v == "right" and c2.get(k) != "right" for k, v in c1.items())
        c["claims made wrong"] = sum(v == "wrong" and c1.get(k) != "wrong" for k, v in c2.items())
        c["wrong before"] = len(bad)
        c["put right"] = sum(c2.get(k) == "right" for k in bad)
        c["wrong gone"] = sum(k not in c2 for k in bad)
        if len(got) > 2:
            c["right in control or first"] = sum(a1[k] == "right" or got[2][1][k] == "right" for k in a1)
        print(n, f.split(".")[-2], dict(c))
        print("    still wrong:", sorted(map(str, bad & {k for k, v in c2.items() if v == "wrong"}))[:12])
        print("    newly wrong:", [str(k) for k, v in c2.items() if v == "wrong" and k not in bad][:12])
        total += c
print("total", dict(total))
print(f"accesses right: {pct(total['right before'], total['accesses'])} -> {pct(total['right before'] + total['added'] - total['broken'], total['accesses'])}")
for d in dirs:
    print(d, line(mean(rows[d])))
