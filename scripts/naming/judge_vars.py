#!/usr/bin/env python3
"""judge_vars.py OUT KEY WORK (GAMEDIR SRCDIR)...: what the judges of
variable and field names read, the author's name hidden as VAR."""
import json, os, random, re, sys
from judge_util import snake
o, kf, work, *gs = sys.argv[1:]
r, key, items = random.Random(9), {}, []
for gd, src in zip(gs[::2], gs[1::2]):
    V = json.load(open(f"{gd}/vars.json"))
    nk = json.load(open(f"{gd}/neutral-key.json"))
    txt = []
    for d, _, fs in os.walk(src):
        for f in fs:
            if f.endswith((".c", ".h")) and os.path.getsize(f"{d}/{f}") < 200000:
                txt.append((f, open(f"{d}/{f}", encoding="latin1").read().replace("\r", "")))
    ans = {}
    for d, (a, rep) in V["arms"].items():
        for l in open(f"{work}/{d}/out.jsonl"):
            if l.startswith("{"):
                x = json.loads(l)
                ans.setdefault(x["id"], {})[a + rep] = x["name"]
    for i, n in V["want"].items():
        field = i.startswith("rec")
        rec = nk[i.split("_")[0]] if field else ""
        ctx = []
        if field:
            for f, s in txt:
                m = re.search(r"struct\s+" + rec + r"\s*\{[^}]*\}[^;]*;", s) or re.search(r"\{[^{}]*\}\s*" + rec + r"\s*;", s)
                if m:
                    ctx.append(re.sub(r"\b" + n + r"\b", "VAR", m[0]))
                    break
        pat = re.compile((r"(?:\.|->)\s*" if field else r"\b") + re.escape(n) + r"\b")
        for f, s in txt:
            for l in s.split("\n"):
                if pat.search(l) and len(ctx) < 13 and l.strip() not in ctx:
                    ctx.append(re.sub(r"\b" + re.escape(n) + r"\b", "VAR", l.strip())[:200])
        c = {}
        for a, x in {**ans.get(i, {}), "human": n}.items():
            if x != "unknown":
                c.setdefault(snake(x), []).append(a)
        ns = list(c); r.shuffle(ns)
        k = f"{gd.split('/')[-1]}:{i}"
        key[k] = {chr(97 + j): [x, c[x]] for j, x in enumerate(ns)}
        items.append(f"==== {k} ==== ({'a field of ' + rec if field else 'a variable'})\n" + "\n".join(ctx) + "\n-- candidates\n" + "\n".join(f"{chr(97+j)}: {x}" for j, x in enumerate(ns)))
r.shuffle(items)
open(o, "w").write("\n\n".join(items) + "\n")
json.dump(key, open(kf, "w"), indent=1)
print(len(items), sum(len(v) for v in key.values()), "names")
