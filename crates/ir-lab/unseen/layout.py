#!/usr/bin/env python3
"""Draws a program's struct layouts: layout.py SPEC SEED > layout.h

SPEC holds `struct NAME`, then a field a line: `TYPE|TYPE.. NAME[N|N..]`.
The order of the fields, each one's type and each array's length are drawn
from the seed; `? TYPE.. NAME` is a field no code uses, there half the time.
So who knows how such a struct is usually laid out can't guess this one.
`fixed` after the struct's name keeps its order (bitfields)."""
import random, re, sys

spec, seed = open(sys.argv[1]).read(), int(sys.argv[2])
r = random.Random(f"{seed}:{sys.argv[1].rsplit('/', 2)[-2]}")
structs = []
for l in spec.splitlines():
    l = l.split("#")[0].rstrip()
    if not l.strip():
        continue
    if l.startswith("struct"):
        w = l.split()
        structs.append((w[1], "fixed" in w, []))
        continue
    l = l.strip()
    if l.startswith("?"):
        l = l[1:].strip()
        if r.random() < 0.5:
            continue
    m = re.match(r"(.*?)\s*(\(\*\w+\).*|\w+(?:\s*:\s*\d+)?(?:\[.*\])?)$", l)
    ty = r.choice(m[1].split("|"))
    name = re.sub(r"\[([\d|]+)\]", lambda m: f"[{r.choice(m[1].split('|'))}]", m[2])
    structs[-1][2].append(f"{ty} {name};")
print("/* Drawn by layout.py, seed %d. */" % seed)
for n, _, _ in structs:
    print(f"struct {n};")
for n, fixed, fs in structs:
    if not fixed:
        r.shuffle(fs)
    print(f"struct {n} {{")
    for f in fs:
        print("    " + f)
    print("};")
