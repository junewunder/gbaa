#!/usr/bin/env python3
"""vars.py GAMEDIR WORK NAMES.toml: the test of whether function names help
variable and field names. The same print three ways (functions unnamed, named
by an earlier namer, named by the author), twice each, and the ids to name."""
import hashlib, json, os, random, re, sys, tomllib
from evidence import Game, F
gd, work, nt = sys.argv[1:4]
g = Game(f"{gd}/cfg-neutral.json")
T = {int(k, 16): v["name"] for k, v in tomllib.load(open(nt, "rb"))["functions"].items()}
P = {int(k, 16): v for k, v in json.load(open(f"{gd}/pass1.json")).items()}
key = json.load(open(f"{gd}/neutral-key.json"))
ks = [k for k in g.dump if k not in g.anchors]
text = "\n\n".join(g.show(k, "as", {}, {}) for k in ks) + "\n"
seen = set(re.findall(r"\b(?:rec\d+_\w+|g_[0-9a-f]{8})\b", text))
lib = re.compile(r"^(__|_|mm|mp_|completed|object|attr\d|dummy|fill)")
ok = sorted(i for i in seen if i in key and not lib.match(key[i]) and not re.match(r"g_08", i))
r = random.Random(20261231)
f, v = [i for i in ok if i[0] == "r"], [i for i in ok if i[0] == "g"]
want = sorted(r.sample(f, min(25, len(f))) + r.sample(v, min(15, len(v))))
out = {}
for a, nm in ("none", {}), ("pass1", P), ("true", T):
    t = re.sub(F, lambda m: nm.get(int(m[1], 16), m[0]), text)
    for rep in "12":
        d = hashlib.sha256(f"{gd}{a}{rep}vars".encode()).hexdigest()[:6]
        os.makedirs(f"{work}/{d}", exist_ok=True)
        open(f"{work}/{d}/in.txt", "w").write("Wanted: " + " ".join(want) + "\n\n" + t)
        out[d] = [a, rep]
json.dump({"arms": out, "want": {i: key[i] for i in want}}, open(f"{gd}/vars.json", "w"), indent=1)
print(len(f), "fields and", len(v), "variables seen; asking", len(want), out)
print([key[i] for i in want])
