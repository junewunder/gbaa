#!/usr/bin/env python3
"""From a font's glyphs, read off a sheet, to a game's text.

decode.py ROM READING... --out FILE.json: READING files hold `HEX CHAR` lines
(tile on the sheet, character), one per reader. Nothing says which byte draws
which tile: that offset is found by trying all 256 and counting dictionary
words in the whole ROM. Then the end code, the codes inside text and the
strings come from what surrounds readable runs.
"""
import json, re, sys
from collections import Counter
from concurrent.futures import ProcessPoolExecutor

BASE = 0x08000000
WORDS = None


def words():
    global WORDS
    if WORDS is None:
        WORDS = {w.strip().lower() for w in open("/usr/share/dict/words", errors="ignore")}
        WORDS = {w for w in WORDS if len(w) >= 4 and w.isalpha() and len(set(w)) > 2}
    return WORDS


def reading(paths):
    """What each tile shows, by the readers' vote; tiles they disagree on."""
    votes, split = {}, []
    for p in paths:
        for l in open(p):
            f = l.split()
            if len(f) < 2:
                continue
            c = " " if f[1] == "SPACE" else f[1]
            if len(c) == 1:
                votes.setdefault(int(f[0], 16), []).append((c, len(f) == 2))
    out = {}
    for t, v in votes.items():
        n = Counter()
        for c, sure in v:
            n[c] += 1 if sure else 0.5
        out[t] = n.most_common(1)[0][0]
        if len(n) > 1:
            split.append((t, dict(n)))
    return out, split


def table(glyphs, d):
    t = bytearray(256)
    for g, c in glyphs.items():
        if 0 < g + d < 256:
            t[g + d] = ord(c)
    return bytes(t)


def trial(a):
    path, glyphs, d = a
    rom = open(path, "rb").read()
    text = rom.translate(table(glyphs, d))
    # Whole words only: a letter run with nothing alphabetic beside it.
    n = sum(len(w) - 3 for w in re.findall(rb"(?<![A-Za-z])[A-Za-z][a-z]{3,}(?![A-Za-z])|(?<![A-Za-z])[A-Z]{4,}(?![A-Za-z])", text)
            if w.decode().lower() in words())
    return n, d


def strings(rom, t):
    known = {i for i in range(256) if t[i]}
    text = rom.translate(t)
    # Runs a reader would call text, to learn the codes round them from.
    sure = [m for m in re.finditer(rb"[ -~]{8,}", text)
            if sum(w.decode().lower() in words() for w in re.findall(rb"[A-Za-z]{4,}", m.group())) >= 1]
    after, inside = Counter(), Counter()
    w = memoryview(rom[: len(rom) & ~3]).cast("I")
    ptr = {x - BASE for x in w if BASE <= x < BASE + len(rom)}
    ends = {m.end() for m in sure}
    starts = {m.start() for m in sure}
    for e in ends:
        if e < len(rom):
            after[rom[e]] += 1
    # What stands before text something points at is the end of the text
    # before it.
    before = Counter(rom[p - 1] for p in ptr if p and p in starts)
    end = max(after, key=lambda b: after[b] * (1 + 4 * before[b])) if after else 0
    for e in ends:
        gap = 0
        while gap <= 12 and e + gap < len(rom) and rom[e + gap] not in known and rom[e + gap] != end:
            gap += 1
        if gap and e + gap < len(rom) and rom[e + gap] in known:
            for b in set(rom[e : e + gap]):
                inside[b] += 1
    codes = {b for b, n in inside.items() if n >= 3}
    # A new line is the code most often followed by a capital or a word.
    line = max(codes, key=lambda b: len(re.findall(re.escape(bytes([b])) + b"(?=[" + re.escape(bytes(known)) + b"]{3})", rom)), default=None)
    found = []
    ok = known | codes
    i = 0
    while i < len(rom):
        if rom[i] not in ok:
            i += 1
            continue
        j = i
        while j < len(rom) and rom[j] in ok:
            j += 1
        if j < len(rom) and rom[j] == end:
            # A string starts where something points, else after the last end.
            s = next((k for k in range(i, j) if k in ptr), i)
            while s < j and rom[s] in codes:
                s += 1
            # A length byte before the text (it counts the end or doesn't).
            if s not in ptr and rom[s] in (j - s - 1, j - s):
                s += 1
            txt = "".join(chr(t[b]) if t[b] else "\n" if b == line else "" for b in rom[s:j])
            let = sum(c.isalpha() for c in txt)
            ws = re.findall(r"[A-Za-z]{4,}", txt)
            good = sum(x.lower() in words() for x in ws)
            if (s in ptr and let >= 2 and let * 2 >= len(txt) and len(txt) >= 2) or (good and good * 2 >= len(ws)) or (
                s in ptr and rom[s - 1] == end and 2 <= len(txt) <= 3 and txt.isalnum() and let
            ):
                found.append(dict(at=s + BASE, text=txt, pointed=s in ptr, words=good))
        i = j + 1
    return found, end, sorted(codes)


def main():
    a = sys.argv[1:]
    out = a[a.index("--out") + 1]
    paths = [p for p in a[1:] if p != "--out" and p != out]
    glyphs, split = reading(paths)
    lo, hi = min(glyphs), max(glyphs)
    with ProcessPoolExecutor(6) as ex:
        s = sorted(ex.map(trial, [(a[0], glyphs, d) for d in range(-lo, 256 - lo)]), reverse=True)
    print("readers disagree on", split)
    print("offset, words:", s[0], "next best", s[1:3])
    rom = open(a[0], "rb").read()
    t = table(glyphs, s[0][1])
    f, end, codes = strings(rom, t)
    print(f"end {end:#x}, codes inside text {[hex(c) for c in codes]}, {len(f)} strings, "
          f"{sum(len(x['text']) for x in f)} characters")
    json.dump(dict(table={f"{i:02x}": chr(c) for i, c in enumerate(t) if c}, end=end, codes=codes, strings=f),
              open(out, "w"), indent=1)


if __name__ == "__main__":
    main()
