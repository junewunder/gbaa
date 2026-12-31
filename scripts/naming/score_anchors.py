#!/usr/bin/env python3
"""score_anchors.py NAMES.toml DUMP ANCHORS.json: rule names against the truth,
and how much of the game's own code stands within one call of one."""
import json, re, sys, tomllib
T = {int(k, 16): v for k, v in tomllib.load(open(sys.argv[1], "rb"))["functions"].items()}
dump = {int(m[1], 16): m[2] for m in re.finditer(r"@@ ([0-9a-f]{8})\n(.*?)(?=\n@@ |\Z)", open(sys.argv[2]).read(), re.S)}
A = {int(k, 16): v for k, v in json.load(open(sys.argv[3])).items()}
norm = lambda s: re.sub(r"^bios_|_|\W", "", s).lower()
mine = lambda k: (T.get(k, {}).get("src") or "").startswith("/") or bool(T.get(k, {}).get("proto"))
right = wrong = 0
for k, v in A.items():
    t = T.get(k, {}).get("name")
    if v["how"].startswith("only"):
        continue
    ok = t and (norm(t) == norm(v["name"]) or norm(v["name"]) in norm(t) or t in v.get("also", []))
    right += bool(ok)
    wrong += not ok
    if not ok:
        print("  differs:", hex(k), v, "truth", t)
print(f"{right} right, {wrong} not, of {len(A)} named; {len(A)/len(dump):.1%} of {len(dump)} functions")
for k, v in A.items():
    if v["how"].startswith("only"):
        print("  register rule:", v["name"], "| truth", T.get(k, {}).get("name"))
game = [k for k in dump if k not in A and T.get(k)]
hw = lambda t: bool(re.search(r"\b0x4000[0-9a-f]{3}\b|\b0x[567]0[0-9a-f]{5}\b", t))
near = {k for k in game if hw(dump[k]) or any(int(c, 16) in A for c in re.findall(r"f_([0-9a-f]{8})", dump[k]) if int(c, 16) != k)}
call = {k for k in game if any(int(c, 16) in near for c in re.findall(r"f_([0-9a-f]{8})", dump[k]) if int(c, 16) != k)}
print(f"of {len(game)} others: {len(near)} ({len(near)/len(game):.0%}) touch hardware or call an anchor, {len(near|call)} ({len(near|call)/len(game):.0%}) within one more call")
