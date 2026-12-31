#!/usr/bin/env python3
"""score_text.py TREE ROM TEXT.json SECRET.json: decoded text against the source's.

TREE is the unshuffled source; its string literals (and the level scripts'
messages) that are in ROM, shuffled, are the truth.
"""
import glob, json, re, sys
tree, romp, textp, secret = sys.argv[1:5]
M = {ord(k): v for k, v in json.load(open(secret)).items()}
rom = open(romp, "rb").read()
S = re.compile(r'//[^\n]*|/\*.*?\*/|\'(?:\\.|[^\'])\'|"((?:\\.|[^"\\])*)"', re.S)
truth = set()
for f in glob.glob(tree + "/s*/**/*.c", recursive=True):
    s = open(f, encoding="latin1", newline="").read().replace("\r\n", "\n")
    for m in S.finditer(s):
        if m.group(1) is None or "#include" in s[s.rfind("\n", 0, m.start()) + 1 : m.start()]:
            continue
        l = m.group(1).replace("\\\n", "")
        l = re.sub(r"\\x([0-9a-fA-F]{1,2})", lambda x: chr(int(x.group(1), 16)), l)
        truth.add(l.replace("\\r", "\r").replace('\\"', '"').replace("\\n", "\n"))
for f in glob.glob(tree + "/scripts/*.txt"):
    for l in open(f, encoding="latin1").read().split("\n"):
        if l.lower().startswith("message\t"):
            truth.add(l[8:].rstrip("\r").replace("\\\\", "\r"))
got = json.load(open(textp))
at = {}
for x in got["strings"]:
    at[x["at"] - 0x08000000] = x["text"]
clean = lambda s: "".join(c for c in s if c >= " ")
chars = good = n = exact = 0
miss = []
hit = set()
for t in sorted(truth):
    if len(clean(t)) < 2 or not any(c.isalpha() for c in t):
        continue
    enc = bytes(M.get(ord(c), ord(c)) for c in t) + b"\0"
    o = rom.find(enc)
    if o < 0:
        continue
    n += 1
    chars += len(clean(t))
    # The decoded string that covers this one.
    g = next((at[a] for a in at if o <= a < o + len(enc)), "")
    hit |= {a for a in at if rom[a : a + 8] and any(True for k in [rom.find(enc, max(0, a - len(enc)))] if k >= 0 and k <= a < k + len(enc))}
    g = clean(g)
    good += sum(x == y for x, y in zip(g, clean(t)))
    if g == clean(t):
        exact += 1
    else:
        miss.append((clean(t)[:60], g[:60]))
t = {int(k, 16): v for k, v in got["table"].items()}
right = sum(t.get(v) == chr(k) for k, v in M.items())
print(f"table: {right} of {len(M)} shuffled characters right; wrong:", [(chr(k), t.get(v)) for k, v in M.items() if t.get(v) != chr(k)])
print(f"strings: {exact} of {n} exact ({exact/n:.1%}); characters {good} of {chars} ({good/chars:.1%}); "
      f"{len(at) - len(hit)} of {len(at)} extracted aren't source text")
for m in miss[:12]:
    print("  ", m)
