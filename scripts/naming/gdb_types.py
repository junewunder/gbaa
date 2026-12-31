#!/usr/bin/env python3
"""gdb_types.py NAMES.toml ELF GDB OUT.toml: the types of globals pret-names left `void`, from gdb,
and typedefs of structs spelled as the structs."""
import re, subprocess, sys
src, elf, gdb, out = sys.argv[1:5]
s = open(src).read()
known = {m[1] for m in re.finditer(r'\[types\."struct (\w+)"\]', s)}
bare = {m[1] for m in re.finditer(r'\[types\."(\w+)"\]', s)}
fix = lambda t: re.sub(r"(?<!struct )\b(\w+)\b", lambda m: "struct " + m[1] if m[1] in known and m[1] not in bare else m[1], t)
v = [(m[1], m[2]) for m in re.finditer(r'(?m)^(0x0[238][0-9a-f]{6}) = \{ name = "(\w+)"[^\n]*type = "void"', s)]
cmd = [gdb, "-batch", "-nx", elf]
for _, n in v:
    cmd += ["-ex", f"echo @{n}@", "-ex", f"whatis {n}"]
r = subprocess.run(cmd, capture_output=True, text=True).stdout
ty = {m[1]: m[2].strip() for m in re.finditer(r"@(\w+)@type = ([^\n@]*)", r)}
n = 0
def one(m):
    global n
    t = ty.get(m[2])
    if not t or "data variable" in t or "(" in t:
        return m[0]
    n += 1
    return m[0].replace('type = "void"', f'type = "{fix(t.replace("const ", "").replace("volatile ", ""))}"')
s = re.sub(r'(?m)^(0x0[238][0-9a-f]{6}) = \{ name = "(\w+)"[^\n]*', one, s)
s = re.sub(r'proto = "[^"]*"', lambda m: fix(m[0]) if not m[0].startswith("fixproto") else m[0], s)
s = re.sub(r'(?m)^(\s*\{ .*?type = ")([^"]*)(")', lambda m: m[1] + fix(m[2]) + m[3], s)
open(out, "w").write(s)
print(len(v), "void globals,", n, "typed")
