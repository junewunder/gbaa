#!/usr/bin/env python3
"""own_types.py OUT.jsonl FACTS: a whole-program reader's records and
variables as ir-lab facts (its function names left out)."""
import json, re, sys
size = {"u8": 1, "i8": 1, "s8": 1, "bool": 1, "u16": 2, "i16": 2, "s16": 2, "u32": 4, "i32": 4, "s32": 4}
fixt = lambda t: {"i8": "s8", "i16": "s16", "i32": "s32", "bool": "u8", "int": "s32"}.get(t, t)
R = [json.loads(l) for l in open(sys.argv[1]) if l.strip().startswith("{")]
S = {r["struct"]: r for r in R if "struct" in r and str(r.get("size", "")).isdigit()}
out, bad = [], 0
def ty(t):
    global bad
    t = str(t).strip().replace("*const ", "*").replace("*mut ", "*").replace("struct ", "")
    m = re.match(r"\[(\w+);\s*(\d+)\]$", t) or re.match(r"(\w+)\s*\[(\d+)\]$", t)
    if m and (fixt(m[1]) in size or m[1] in S):
        return f"{'struct ' if m[1] in S else ''}{fixt(m[1])}[{m[2]}]"
    b = re.sub(r"^\*|\*$|^Ptr<|>$|^&", "", t).strip()
    if b != t:
        return f"struct {b} *" if b in S else "u32"
    if t in S:
        return f"struct {t}"
    if fixt(t) in size:
        return fixt(t)
    bad += 1
    return None
for n, r in S.items():
    out.append(f"struct {n} {r['size']}")
    used = set()
    for f in sorted(r.get("fields", []), key=lambda f: int(str(f["off"]), 0)):
        t = ty(f.get("type", "")); nm = re.sub(r"\W", "_", str(f.get("name", "")))
        if t and nm and nm not in used and nm != "unknown":
            used.add(nm)
            out.append(f"  {int(str(f['off']), 0)} {t} {nm}")
seen = set()
for n, r in S.items():
    for m in re.finditer(r"0x(0?[23][0-9a-f]{6})\b", str(r.get("where", ""))):
        a = int(m[1], 16)
        if a not in seen:
            seen.add(a)
            c = re.search(r"\b(\d+)\b(?! *bytes)", re.sub(r"0x[0-9a-f]+", "", str(r["where"])))
            out.append(f"global {a:#010x} {n}_list struct {n}[{c[1] if c and 1 < int(c[1]) < 200 else 8}]" if "array" in str(r["where"]) or "[" in str(r["where"]) or c else f"global {a:#010x} {n}_data struct {n}")
for r in R:
    m = re.match(r"g_([0-9a-f]{8})$", str(r.get("id", "")))
    if m and int(m[1], 16) not in seen and r.get("name", "unknown") != "unknown":
        t = ty(r.get("type", ""))
        if t:
            out.append(f"global 0x{m[1]} {r['name']} {t}")
names = set()
for i, l in enumerate(out):
    if l.startswith("global"):
        w = l.split(" ")
        while w[2] in names:
            w[2] += "_2"
        names.add(w[2])
        out[i] = " ".join(w)
open(sys.argv[2], "w").write("\n".join(out) + "\n")
print(len(S), "records,", sum(l.startswith("global") for l in out), "globals,", bad, "types not understood")
