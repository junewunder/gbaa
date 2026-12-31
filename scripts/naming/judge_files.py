#!/usr/bin/env python3
"""judge_files.py GAMEDIR WORK NAMES.toml SRCROOT LEAK OUTDIR PARTS: what the judges read, and the key."""
import json, random, re, sys, tomllib, os
gd, work, nt, src, leak, od, parts = sys.argv[1:8]
sys.argv = [sys.argv[0], gd, work, nt]
sys.path.insert(0, __file__.rsplit("/", 1)[0])
from table import arms, T
from judge_util import snake
arms = dict(arms)
arms["human"] = {k: {"name": T[int(k, 16)]["name"]} for k in open(f"{gd}/s").read().split()}
arms["nocode"] = {r["id"][2:]: r for r in (json.loads(l) for l in open(leak) if l.strip().startswith("{"))}

def body(k):
    t = T[int(k, 16)]
    f = t.get("src", "")
    p = src + "/" + (re.sub(r"^/w/\w+/", "", f) if f.startswith("/w/") else "source/" + f.split("/")[-1])
    s = open(p, encoding="latin1").read().replace("\r\n", "\n") if os.path.isfile(p) else ""
    for m in re.finditer(r"(?m)^[A-Za-z_][^\n;{}()]*\b" + re.escape(t["name"]) + r"\s*\([^;{]*\)\s*\{", s):
        d, i = 0, m.end() - 1
        while True:
            d += {"{": 1, "}": -1}.get(s[i], 0)
            i += 1
            if d == 0:
                return re.sub(r"\b" + re.escape(t["name"]) + r"\b", "FUNC", s[m.start() : i])
    return None
r = random.Random(5)
key, items = {}, []
for k in open(f"{gd}/s").read().split():
    b = body(k)
    if not b:
        print("no source:", T[int(k, 16)]["name"])
        continue
    c = {}
    for a, v in arms.items():
        n = v.get(k, {}).get("name", "unknown" if a != "c9" else None)
        if n and n != "unknown":
            c.setdefault(snake(n), []).append(a)
    ns = list(c)
    r.shuffle(ns)
    key[k] = {chr(97 + i): [n, c[n]] for i, n in enumerate(ns)}
    items.append(f"==== f_{k} ====\n{b}\n-- candidates\n" + "\n".join(f"{chr(97+i)}: {n}" for i, n in enumerate(ns)))
json.dump(key, open(f"{gd}/judge-key.json", "w"), indent=1)
os.makedirs(od, exist_ok=True)
n = int(parts)
for i in range(n):
    open(f"{od}/part{i+1}.txt", "w").write("\n\n".join(items[i::n]) + "\n")
print(len(items), "functions,", sum(len(v) for v in key.values()), "distinct names")
