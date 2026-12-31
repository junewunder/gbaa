#!/usr/bin/env python3
"""Names by rule: BIOS wrappers, library functions, hardware-register users.

anchors.py ROM DUMP LIB... --out FILE.json: DUMP is `ir-lab dump`'s text (its
functions and their print), LIB an .a or .o of a library the game may hold.
A library function is named where its bytes, but for what the linker fills in,
start a function of the ROM and no other library function has the same bytes.
"""
import json, re, struct, sys

BIOS = {0: "SoftReset", 1: "RegisterRamReset", 2: "Halt", 3: "Stop", 4: "IntrWait", 5: "VBlankIntrWait", 6: "Div",
        7: "DivArm", 8: "Sqrt", 9: "ArcTan", 10: "ArcTan2", 11: "CpuSet", 12: "CpuFastSet", 14: "BgAffineSet",
        15: "ObjAffineSet", 16: "BitUnPack", 17: "LZ77UnCompWram", 18: "LZ77UnCompVram", 19: "HuffUnComp",
        20: "RLUnCompWram", 21: "RLUnCompVram", 22: "Diff8bitUnFilterWram", 25: "SoundBias", 31: "MidiKey2Freq", 37: "MultiBoot"}
REGS = {}
for n, o in dict(DISPCNT=0, DISPSTAT=4, VCOUNT=6, BG0CNT=8, BG1CNT=10, BG2CNT=12, BG3CNT=14, BG0HOFS=16, BG0VOFS=18, BG1HOFS=20,
                 BG1VOFS=22, BG2HOFS=24, BG2VOFS=26, BG3HOFS=28, BG3VOFS=30, BG2PA=32, BG2PB=34, BG2PC=36, BG2PD=38, BG2X=40, BG2Y=44,
                 BG3PA=48, BG3PB=50, BG3PC=52, BG3PD=54, BG3X=56, BG3Y=60, WIN0H=64, WIN1H=66, WIN0V=68, WIN1V=70, WININ=72, WINOUT=74,
                 MOSAIC=76, BLDCNT=80, BLDALPHA=82, BLDY=84, SOUND1CNT_L=96, SOUND1CNT_H=98, SOUND1CNT_X=100, SOUND2CNT_L=104,
                 SOUND2CNT_H=108, SOUND3CNT_L=112, SOUND3CNT_H=114, SOUND3CNT_X=116, SOUND4CNT_L=120, SOUND4CNT_H=124, SOUNDCNT_L=128,
                 SOUNDCNT_H=130, SOUNDCNT_X=132, SOUNDBIAS=136, WAVE_RAM=144, FIFO_A=160, FIFO_B=164, DMA0SAD=176, DMA0DAD=180,
                 DMA0CNT=184, DMA1SAD=188, DMA1DAD=192, DMA1CNT=196, DMA2SAD=200, DMA2DAD=204, DMA2CNT=208, DMA3SAD=212, DMA3DAD=216,
                 DMA3CNT=220, TM0CNT_L=256, TM0CNT_H=258, TM1CNT_L=260, TM1CNT_H=262, TM2CNT_L=264, TM2CNT_H=266, TM3CNT_L=268,
                 TM3CNT_H=270, SIODATA32=288, SIOMULTI2=292, SIOMULTI3=294, SIOCNT=296, SIOMLT_SEND=298, KEYINPUT=304, KEYCNT=306,
                 RCNT=308, JOYCNT=320, JOY_RECV=336, JOY_TRANS=340, JOYSTAT=344, IE=512, IF=514, WAITCNT=516, IME=520).items():
    REGS[0x04000000 + o] = "REG_" + n


def members(path):
    d = open(path, "rb").read()
    if d[:8] != b"!<arch>\n":
        yield path.split("/")[-1], d
        return
    i, names = 8, b""
    while i + 60 <= len(d):
        n, size = d[i : i + 16].decode().strip(), int(d[i + 48 : i + 58])
        b = d[i + 60 : i + 60 + size]
        if n == "//":
            names = b
        elif n != "/":
            if n[0] == "/":
                n = names[int(n[1:]) :].split(b"/")[0].decode()
            yield n.rstrip("/"), b
        i += 60 + size + (size & 1)


def functions(e):
    """(name, bytes, fixed-byte mask, thumb) of an ELF object's functions."""
    if e[:4] != b"\x7fELF":
        return
    shoff, = struct.unpack_from("<I", e, 32)
    n = struct.unpack_from("<H", e, 48)[0]
    S = [struct.unpack_from("<10I", e, shoff + 40 * i) for i in range(n)]
    data = lambda s: e[s[4] : s[4] + s[5]] if s[1] != 8 else b""
    cstr = lambda t, o: t[o : t.index(b"\0", o)].decode()
    for s in S:
        if s[1] != 2:
            continue
        st = data(S[s[6]])
        syms = [struct.unpack_from("<IIIBBH", data(s), k) for k in range(0, s[5], 16)]
        rel = {}
        for r in S:
            if r[1] in (9, 4):
                step = 8 if r[1] == 9 else 12
                rel.setdefault(r[7], []).extend(struct.unpack_from("<I", data(r), k)[0] for k in range(0, r[5], step))
        for sec in range(n):
            if not S[sec][2] & 4 or S[sec][1] != 1:
                continue
            code = data(S[sec])
            here = sorted((v & ~1, cstr(st, nm), size, info, v & 1) for nm, v, size, info, _, x in syms if x == sec)
            marks = [(v, nm) for v, nm, *_ in here if nm in ("$t", "$a", "$d") or nm[:3] in ("$t.", "$a.", "$d.")]
            real = [h for h in here if not h[1].startswith("$") and h[1] and (h[3] & 15) in (0, 2) and (h[3] >> 4 or (h[3] & 15) == 2)]
            for i, (v, nm, size, info, t) in enumerate(real):
                end = v + size if size else next((x[0] for x in real[i + 1 :] if x[0] > v), len(code))
                b = code[v:end]
                fixed = bytearray(b"\1" * len(b))
                for o in rel.get(sec, []):
                    for k in range(o - v, o - v + 4):
                        if 0 <= k < len(b):
                            fixed[k] = 0
                mode = [m for m in marks if m[0] <= v]
                thumb = bool(t) or (bool(mode) and mode[-1][1].startswith("$t"))
                yield nm, b, fixed, thumb


def main():
    a = sys.argv[1:]
    out = a.pop(a.index("--out") + 1)
    a.remove("--out")
    rom = open(a[0], "rb").read()
    dump = {int(m[1], 16): m[2] for m in re.finditer(r"@@ ([0-9a-f]{8})\n(.*?)(?=\n@@ |\Z)", open(a[1]).read(), re.S)}
    named = {}
    for k in dump:
        o = (k & ~1) - 0x08000000
        if not 0 <= o < len(rom):
            continue
        if k & 1:
            h = struct.unpack_from("<8H", rom, o)
            for i, x in enumerate(h[:4]):
                if x >> 8 == 0xDF:
                    if any(y == 0x4770 or y & 0xFF00 == 0xBD00 for y in h[i + 1 : i + 4]):
                        named[k] = dict(name="bios_" + BIOS.get(x & 255, f"swi_{x & 255:02x}"), how="BIOS wrapper")
                    break
                if x & 0xF800 == 0xF000 or x >> 12 == 0xD:
                    break
    libs = [(nm, b, f, t, mod) for p in a[2:] for mod, e in members(p) for nm, b, f, t in functions(e) if sum(f) >= 10]
    unsure = 0
    for k in dump:
        o = (k & ~1) - 0x08000000
        if k in named or not 0 <= o < len(rom):
            continue
        hits = {}
        for nm, b, f, t, mod in libs:
            if t == bool(k & 1) and rom[o] in (b[0],) + ((rom[o],) if not f[0] else ()) and o + len(b) <= len(rom):
                if all(not y or x == z for x, y, z in zip(b, f, rom[o : o + len(b)])):
                    hits.setdefault(sum(f), set()).add(nm)
        if hits:
            best = hits[max(hits)]
            plain = {x.lstrip("_") for x in best}
            if len(plain) == 1 or len(best) == 1:
                named[k] = dict(name=min(best, key=len), how="library bytes", fixed=max(hits))
            else:
                named[k] = dict(name=sorted(best, key=lambda x: (x.startswith("_"), len(x), x))[0], how="library bytes, shared", also=sorted(best)[:6])
                unsure += 1
    for k, t in dump.items():
        if k in named:
            continue
        body = [l.strip() for l in t.split("\n")[1:-2] if l.strip() and l.strip() != "}"]
        mem = [int(x, 16) for x in re.findall(r"at\(0x([0-9a-f]+)\)", t)]
        regs = sorted({REGS.get(x & ~1) or REGS.get(x & ~3) for x in mem if x >> 24 == 4} - {None})
        other = [x for x in mem if x >> 24 != 4] or "*g_" in t or re.search(r"\bf_[0-9a-f]{8}\(", t.split("\n", 1)[1])
        if regs and not other and len(regs) <= 2 and len(body) <= 4:
            wr = re.search(r"at\(0x4[0-9a-f]+\) [|&^+-]?= ", t)
            named[k] = dict(name=("set_" if wr else "read_") + "_".join(regs), how="only touches a register")
    json.dump({f"{k:08x}": v for k, v in named.items()}, open(out, "w"), indent=1)
    print(len(dump), "functions,", len(named), "named by rule,", unsure, "of them by bytes several library functions share")


if __name__ == "__main__":
    main()
