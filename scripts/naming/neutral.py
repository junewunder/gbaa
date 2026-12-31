#!/usr/bin/env python3
"""neutral.py TYPED.toml OUT.toml KEY.json: the same layouts with every record,
field, enum and variable name replaced by a number, and the key to them."""
import json, re, sys
L = open(sys.argv[1]).read().split("\n")
prim = {"int", "u8", "u16", "u32", "s8", "s16", "s32", "void", "short", "unsigned", "char", "long", "const", "bool", "struct", "enum", "union"}
rec, key, sec, cur, out, n = {}, {}, "", None, [], 0
for l in L:
    m = re.match(r'\[types\."(?:(struct|enum|union) )?(.*)"\]', l)
    if m:
        k = ("e" if m[1] == "enum" else "rec") + str(len(rec) + 1)
        rec[m[2]] = k
        if re.match(r"t[a-z_]", m[2]):
            rec.setdefault(m[2][1:].lstrip("_"), k)
def ty(t):
    return re.sub(r"[A-Za-z_]\w*", lambda m: rec.get(m[0], m[0]), t)
for l in L:
    if l.startswith("["):
        sec = l
        m = re.match(r'\[types\."(?:(struct|enum|union) )?(.*)"\]', l)
        cur = rec[m[2]] if m else None
        if m:
            key.setdefault(cur, m[2])
            l = f'[types."{m[1] + " " if m[1] else ""}{cur}"]'
    if sec.startswith("[values"):
        continue
    if cur and (m := re.match(r'(\s*\{ name = ")([^"]*)(".*)', l)):
        o = re.search(r"(?:off|value) = (-?\w+)", m[3])
        nm = f"{cur}_{o[1].replace('-', 'n')}"
        while nm in key:
            nm += "b"
        key[nm] = m[2]
        l = m[1] + nm + m[3]
    if sec == "[data]" and (m := re.match(r'0x([0-9a-f]{8}) = \{ name = "([^"]*)"(.*)', l)):
        key[f"g_{m[1]}"] = m[2]
        l = f'0x{m[1]} = {{ name = "g_{m[1]}"' + re.sub(r', aliases = \[[^\]]*\]', "", m[3])
    l = re.sub(r'((?:type|proto) = ")([^"]*)', lambda m: m[1] + ty(m[2]), l)
    out.append(l)
open(sys.argv[2], "w").write("\n".join(out))
json.dump(key, open(sys.argv[3], "w"), indent=1)
