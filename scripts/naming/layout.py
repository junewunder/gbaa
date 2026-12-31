#!/usr/bin/env python3
"""layout.py GAMEDIR WORK ARM REP BATCH...: writes an arm's evidence under a
folder name that says nothing, and keeps the key in GAMEDIR/key.json."""
import hashlib, json, os, subprocess, sys
gd, work, arm, rep, *bs = sys.argv[1:]
extra = []
if "--" in bs:
    i = bs.index("--"); bs, extra = bs[:i], bs[i + 1 :]
key = f"{gd}/key.json"
K = json.load(open(key)) if os.path.exists(key) else {}
for b in bs:
    d = hashlib.sha256(f"{gd}{arm}{rep}{b}v2".encode()).hexdigest()[:6]
    os.makedirs(f"{work}/{d}", exist_ok=True)
    subprocess.run(["python3", __file__.rsplit("/", 1)[0] + "/evidence.py", f"{gd}/cfg{'-typed' if 'T' in arm else '-own' if 'O' in arm else ''}.json", arm.replace("T", "").replace("O", ""), f"{work}/{d}/in.txt", "--ids", f"{gd}/{b}", *extra], check=True)
    K[d] = [arm, rep, b]
    print(d, arm, rep, b, os.path.getsize(f"{work}/{d}/in.txt"))
json.dump(K, open(key, "w"), indent=1)
