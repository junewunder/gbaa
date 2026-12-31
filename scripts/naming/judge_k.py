#!/usr/bin/env python3
"""judge_k.py GAMEDIR WORK SYMBOLS.csv SRC LEAK OUTDIR PARTS KEY: the judges'
files for a game whose reference is another decompilation (arm `ref`)."""
import csv, json, os, random, re, sys
from judge_util import snake
gd, work, sy, src, leak, od, parts, kf = sys.argv[1:]
N = {int(r["vma"], 16): r["name"] for r in csv.DictReader(open(sy))}
K = json.load(open(f"{gd}/key.json"))
A = {}
for d, (a, rep, b) in K.items():
    if os.path.exists(f"{work}/{d}/out.jsonl"):
        for l in open(f"{work}/{d}/out.jsonl"):
            if l.startswith("{"):
                x = json.loads(l)
                A.setdefault(str(x["id"])[2:], {})[a + rep] = x
for l in open(leak):
    if l.startswith("{"):
        x = json.loads(l)
        A.setdefault(x["id"][2:], {})["nocode"] = x
txt = [open(f"{d}/{f}", encoding="utf8", errors="replace").read() for d, _, fs in os.walk(src) for f in fs if f.endswith(".c")]
r, key, items = random.Random(11), {}, []
for k in open(f"{gd}/s").read().split():
    n = N.get(int(k, 16) & ~1)
    b = None
    for s in txt:
        for m in re.finditer(r"(?m)^(?:/\*(?:(?!\*/)[\s\S])*\*/\n)?[A-Za-z_][^\n;{}()]*\b" + re.escape(n or "?") + r"\s*\([^;{]*\)\s*\{", s):
            d, i = 0, m.end() - 1
            while True:
                d += {"{": 1, "}": -1}.get(s[i], 0)
                i += 1
                if d == 0:
                    break
            b = re.sub(r"\b" + re.escape(n) + r"\b", "FUNC", s[m.start() : i])
    if not b:
        print("no source", k, n); continue
    c = {}
    for a, x in {**A.get(k, {}), "ref": {"name": n}}.items():
        if x["name"] != "unknown" and not x["name"].startswith("sub_"):
            c.setdefault(snake(x["name"]), []).append(a)
    ns = list(c); r.shuffle(ns)
    key[k] = {chr(97 + i): [x, c[x]] for i, x in enumerate(ns)}
    items.append(f"==== f_{k} ====\n{b}\n-- candidates\n" + "\n".join(f"{chr(97+i)}: {x}" for i, x in enumerate(ns)))
json.dump(key, open(kf, "w"), indent=1)
os.makedirs(od, exist_ok=True)
for i in range(int(parts)):
    open(f"{od}/part{i+1}.txt", "w").write("\n\n".join(items[i :: int(parts)]) + "\n")
print(len(items), sum(map(len, key.values())), "names")
