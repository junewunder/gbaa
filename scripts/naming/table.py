#!/usr/bin/env python3
"""table.py GAMEDIR WORK NAMES.toml: every arm's names for the sample, beside the author's."""
import json, sys, tomllib
gd, work, nt = sys.argv[1:4]
T = {int(k, 16): v for k, v in tomllib.load(open(nt, "rb"))["functions"].items()}
K = json.load(open(f"{gd}/key.json"))
arms = {}
for d, (arm, rep, b) in K.items():
    try:
        for l in open(f"{work}/{d}/out.jsonl"):
            l = l.strip()
            if l.startswith("{"):
                r = json.loads(l)
                if str(r.get("id", "")).startswith("f_"):
                    arms.setdefault(f"{arm}{rep}", {})[r["id"][2:]] = r
    except FileNotFoundError:
        pass
if __name__ == "__main__":
    want = sys.argv[4].split(",") if len(sys.argv) > 4 else sorted(arms)
    for k in open(f"{gd}/s").read().split():
        print(T[int(k, 16)]["name"], T[int(k, 16)]["size"], "|", " | ".join(f"{arms[a].get(k, {}).get('name', '-')}:{arms[a].get(k, {}).get('sure', '')}" for a in want))
