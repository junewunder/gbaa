#!/usr/bin/env python3
"""match.py make GAMEDIR DUMP OUTDIR ARM... | score OUTDIR: a check on names that
needs no opinion: a reader gets one arm's names and the unnamed code, shuffled
apart, and says which name belongs to which function."""
import glob, hashlib, json, os, random, sys
from evidence import load
if sys.argv[1] == "make":
    gd, dump, od, *arms = sys.argv[2:]
    D = load(dump); K = json.load(open(f"{gd}/judge-key.json"))
    ks = [k for k in K if int(k, 16) in D]
    for a in arms:
        r = random.Random(3)
        n = {k: next((v[0] for v in K[k].values() if a in v[1]), None) for k in ks}
        have = [k for k in ks if n[k]]
        names = [(k, n[k]) for k in have]; r.shuffle(names)
        d = hashlib.sha256(f"{gd}{a}m".encode()).hexdigest()[:6]
        os.makedirs(f"{od}/{d}", exist_ok=True)
        open(f"{od}/{d}/in.txt", "w").write("Names:\n" + "\n".join(f"{i}: {x}" for i, (_, x) in enumerate(names)) + "\n\nFunctions:\n" + "\n\n".join(D[int(k, 16)] for k in sorted(ks)) + "\n")
        json.dump(dict(arm=a, game=gd, names=names, of=len(ks)), open(f"{gd}/match-{d}.json", "w"))
        print(d, a, len(names), "of", len(ks))
else:
    for f in sorted(glob.glob("out/naming/*/match-*.json")):
        j = json.load(open(f)); d = f[-11:-5]
        p = f"{sys.argv[2]}/{d}/out.json"
        if os.path.exists(p):
            a = json.load(open(p))
            ok = sum(str(a.get(str(i), "")).removeprefix("f_") == k or any(x == n and k2 == str(a.get(str(i), "")).removeprefix("f_") for k2, x in j["names"]) for i, (k, n) in enumerate(j["names"]))
            print(j["game"], j["arm"], f"{ok} of {len(j['names'])} names put on the right function ({ok/j['of']:.0%} of all {j['of']})")
