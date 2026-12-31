#!/usr/bin/env python3
"""The text a namer reads: functions as `ir-lab dump` prints them, with only
the evidence an arm allows.

evidence.py CONFIG.json ARM OUT [--ids FILE] [--names FILE] [--runtime FILE]
CONFIG: rom, dump, anchors, text (decode.py's). ARM letters: a anchors,
s strings, n neighbours (names from --names on callees and callers, and the
lines that call it), r runtime notes. --ids: only those functions, in order.
"""
import json, re, struct, sys

sys.path.insert(0, __file__.rsplit("/", 1)[0])
from anchors import REGS

BASE = 0x08000000
F = r"\bf_([0-9a-f]{8})\b"


def load(p):
    return {int(m[1], 16): m[2].rstrip() for m in re.finditer(r"@@ ([0-9a-f]{8})\n(.*?)(?=\n@@ |\Z)", open(p).read(), re.S)}


class Game:
    def __init__(self, cfg):
        c = json.load(open(cfg))
        self.rom = open(c["rom"], "rb").read()
        self.dump = load(c["dump"])
        self.anchors = {int(k, 16): v["name"] for k, v in json.load(open(c["anchors"])).items() if not v["how"].startswith("only")}
        self.text = {s["at"]: s["text"] for s in json.load(open(c["text"]))["strings"]}
        self.callers = {}
        for k, t in self.dump.items():
            for x in {int(x, 16) for x in re.findall(F, t.split("\n", 1)[1])}:
                self.callers.setdefault(x, []).append(k)
        self.refs = {k: sorted({int(x, 16) for x in re.findall(r"(?:0x|_0)(8[0-9a-f]{6})\b", t.split("\n", 1)[1])}) for k, t in self.dump.items()}
        self.marks = sorted({r for v in self.refs.values() for r in v})

    def strings(self, k):
        """Text a function's constants reach: at the address, or in the
        table there, as text or as a pointer to it."""
        out = []
        for r in self.refs[k]:
            if r & 1 or r in self.dump:
                continue
            if r in self.text:
                out.append((r, "text", [self.text[r]]))
                continue
            end = min(next((m for m in self.marks if m > r), r + 4096), r + 4096)
            got = []
            for a in sorted(self.text):
                if r < a < end:
                    got.append(self.text[a])
            for o in range(r & ~3, end, 4):
                w = self.rom[o - BASE : o - BASE + 4]
                if len(w) == 4 and struct.unpack("<I", w)[0] in self.text:
                    got.append(self.text[struct.unpack("<I", w)[0]])
            if got:
                out.append((r, "table holding", got[:14]))
        return out

    def show(self, k, arm, names, runtime):
        t = self.dump[k]
        me = f"f_{k:08x}"
        known = dict(self.anchors) if "a" in arm else {}
        if "n" in arm:
            known = {**names, **self.anchors}
        known.pop(k, None)
        t = re.sub(F, lambda m: known.get(int(m[1], 16), m[0]), t)
        if "a" in arm:
            t = re.sub(r"\b0x(4000[0-9a-f]{3})\b", lambda m: REGS.get(int(m[1], 16)) or (
                REGS[int(m[1], 16) & ~3] + "+2" if int(m[1], 16) & ~3 in REGS else m[0]), t)
            t = re.sub(r"\b0x((?:3007ff[c8])|(?:[567]0[0-9a-f]{5}))\b", lambda m: m[0] + {
                "3007ffc": " /*interrupt handler address*/", "3007ff8": " /*interrupt flags the BIOS waits on*/"}.get(
                m[1], {"5": " /*palette*/", "6": " /*VRAM*/", "7": " /*OAM*/"}.get(m[1][0], "")), t)
        s = [f"==== {me} ====", t]
        if "s" in arm:
            for a, how, g in self.strings(k):
                s.append(f"-- text: {a:#x} is {how} " + ", ".join(json.dumps(x[:300]) for x in g))
        if "n" in arm:
            for c in self.callers.get(k, [])[:6]:
                ls = [l.strip() for l in self.dump[c].split("\n")[1:] if me in l][:2]
                ls = [re.sub(F, lambda m: known.get(int(m[1], 16), m[0]), l)[:160] for l in ls]
                s.append(f"-- called by {known.get(c, f'f_{c:08x}')}: " + " | ".join(ls))
                if "s" in arm:
                    for a, how, g in self.strings(c)[:2]:
                        s.append(f"     (that caller uses {how} " + ", ".join(json.dumps(x[:60]) for x in g[:5]) + ")")
        if "r" in arm:
            s.append("-- running it: " + runtime.get(f"{k:08x}", "never ran in the recording"))
        return "\n".join(s)


def main():
    a = sys.argv[1:]
    opt = lambda n: a[a.index(n) + 1] if n in a else None
    g = Game(a[0])
    ids = [int(x, 16) for x in open(opt("--ids")).read().split()] if opt("--ids") else [k for k in g.dump if k not in g.anchors]
    names = {int(k, 16): v for k, v in json.load(open(opt("--names"))).items()} if opt("--names") else {}
    rt = json.load(open(opt("--runtime"))) if opt("--runtime") else {}
    open(a[2], "w").write("\n\n".join(g.show(k, a[1].replace("-", ""), names, rt) for k in ids if k in g.dump) + "\n")


if __name__ == "__main__":
    main()
