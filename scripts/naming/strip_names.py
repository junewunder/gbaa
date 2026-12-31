#!/usr/bin/env python3
"""strip_names.py IN.toml OUT.toml: a names file with its types, fields and
globals, but no function's name and no parameter's."""
import re, sys
out = []
sec = ""
for l in open(sys.argv[1]):
    if l.startswith("["):
        sec = l.strip()
    if sec.startswith("[locals") or sec.startswith("[lines"):
        continue
    m = re.match(r"0x([0-9a-f]{8}) = \{ name = \"([^\"]*)\"(.*)", l)
    if sec == "[functions]" and m:
        k, n, rest = m.groups()
        if n not in ("__divsi3", "__udivsi3", "__modsi3", "__umodsi3", "__aeabi_idiv", "__aeabi_uidiv"):
            p = re.search(r'proto = "([^"]*)"', rest)
            proto = ""
            if p and re.search(r"\b" + re.escape(n) + r"\(", p[1]):
                head, args = p[1].split(n + "(", 1)
                args = args.rsplit(")", 1)[0]
                new = []
                for i, x in enumerate(args.split(",")):
                    x = x.strip()
                    new.append(x if x in ("void", "") else re.sub(r"(\w+)((?:\[\w*\])*)$", rf"a{i}\2", x) if "(" not in x else x)
                proto = f', proto = "{head}f_{k}({", ".join(new)})"'
            l = f'0x{k} = {{ name = "f_{k}", size = {(re.search(r"size = ([0-9]+)", rest) or [0, 0])[1]}{proto} }}\n'
    out.append(l)
open(sys.argv[2], "w").write("".join(out))
