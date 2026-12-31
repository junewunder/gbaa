#!/usr/bin/env python3
"""merge.py OLD.json NEW OUT: a round's kept facts, with a later round's over
them: a line about the same thing replaces the old one, `drop ..` takes it away."""
import json, re, sys


def blocks(text):
    out, cur = {}, None
    for l in text.splitlines():
        w = l.partition("#")[0].split()
        if not w or w[0] in ("end", "```"):
            continue
        if l[0].isspace() and cur:
            out[cur] += "\n" + l
            continue
        drop, w = w[0] == "drop", w[1:] if w[0] == "drop" else w
        if len(w) < 2:
            continue
        num = lambda s: str(int(s, 0)) if re.fullmatch(r"-?(0x[0-9a-fA-F]+|\d+)", s) else s
        if w[0] == "struct":
            k = ("struct", w[1] if w[1] != "struct" else w[2])
        else:
            k = tuple(num(x) for x in w[: {"param": 3, "value": 3, "local": 3, "args": 3, "case": 4}.get(w[0], 2)])
        cur = None if drop else k
        out[k] = None if drop else l
    return out


if __name__ == "__main__":
    old = blocks(json.load(open(sys.argv[1]))["given"])
    new = blocks(open(sys.argv[2]).read())
    changed = {k for k in new if k in old and new[k] is not None and new[k].split() != old[k].split()}
    print(f"{sum(k not in old for k in new)} new, {len(changed)} changed, {sum(v is None for v in new.values())} dropped")
    old.update(new)
    open(sys.argv[3], "w").write("\n".join(v for v in old.values() if v is not None) + "\n")
