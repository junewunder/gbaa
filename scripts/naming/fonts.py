#!/usr/bin/env python3
"""Finds tile sheets that look like fonts in a GBA ROM and draws them.

fonts.py ROM OUT [--top N]: ranks runs of tiles, in the ROM as it is and in
every LZ77 block something points at, as 1, 2 and 4 bits a pixel, by how
much they look like letters; writes OUT/sheetK.png (16 tiles a row, numbered)
and OUT/sheets.json. A person or a model then reads the glyphs.
"""
import json, os, sys
import numpy as np
from PIL import Image, ImageDraw

BASE = 0x08000000


def lz77(rom, o):
    """The block at `o`, or None if it isn't one."""
    if rom[o] != 0x10:
        return None
    n = rom[o + 1] | rom[o + 2] << 8 | rom[o + 3] << 16
    if not 256 <= n <= 0x40000:
        return None
    out, i = bytearray(), o + 4
    try:
        while len(out) < n:
            f = rom[i]
            i += 1
            for b in range(8):
                if len(out) >= n:
                    break
                if f & 0x80 >> b:
                    c, d = rom[i], rom[i + 1]
                    i += 2
                    back = ((c & 15) << 8 | d) + 1
                    if back > len(out):
                        return None
                    for _ in range((c >> 4) + 3):
                        out.append(out[-back])
                else:
                    out.append(rom[i])
                    i += 1
    except IndexError:
        return None
    return bytes(out[:n])


def pointers(rom):
    w = np.frombuffer(rom[: len(rom) & ~3], "<u4")
    w = np.unique(w[(w >= BASE + 0xC0) & (w < BASE + len(rom))])
    return [int(x) - BASE for x in w]


def tiles(data, bpp):
    n = len(data) // (8 * bpp)
    a = np.frombuffer(data[: n * 8 * bpp], np.uint8).reshape(n, 8, bpp)
    if bpp == 4:
        return np.stack([a & 15, a >> 4], -1).reshape(n, 8, 8)
    if bpp == 2:
        return np.stack([a >> s & 3 for s in (0, 2, 4, 6)], -1).reshape(n, 8, 8)
    return np.stack([a >> s & 1 for s in range(8)], -1).reshape(n, 8, 8)


def score(t):
    """How much each tile looks like a glyph, 0 to 1."""
    n = len(t)
    bg = np.median(t[:, [0, 7, 7], [7, 7, 0]], axis=1).astype(t.dtype)[:, None, None]
    ink = t != bg
    cover = ink.mean((1, 2))
    s = np.sort(t.reshape(n, 64), 1)
    cols = (np.diff(s, axis=1) != 0).sum(1) + 1
    edge = np.minimum(ink[:, :, 0].sum(1), ink[:, :, 7].sum(1))
    # Letters are strokes: most ink pixels have ink above, below or beside.
    near = np.zeros_like(ink)
    near[:, 1:] |= ink[:, :-1]
    near[:, :-1] |= ink[:, 1:]
    near[:, :, 1:] |= ink[:, :, :-1]
    near[:, :, :-1] |= ink[:, :, 1:]
    joined = (ink & near).sum((1, 2)) / np.maximum(ink.sum((1, 2)), 1)
    turns = (np.diff(ink.astype(np.int8), axis=2) != 0).sum((1, 2))
    ok = (cover > 0.08) & (cover < 0.6) & (cols <= 4) & (edge <= 1) & (joined > 0.85)
    ok &= (turns >= 6) & (turns <= 40)
    # The same tile again and again is a pattern, not a font.
    _, inv, cnt = np.unique(t.reshape(n, 64), axis=0, return_inverse=True, return_counts=True)
    return ok * (cnt[inv.reshape(-1)] <= 3)


def runs(data, bpp, span):
    out = []
    for shift in range(0, 8 * bpp, 4) if bpp < 4 else range(0, 32, 4):
        t = tiles(data[shift:], bpp)
        if len(t) < span:
            continue
        c = np.concatenate([[0.0], np.cumsum(score(t))])
        w = (c[span:] - c[:-span]) / span
        while True:
            i = int(w.argmax())
            if w[i] < 0.45:
                break
            out.append((float(w[i]), shift + i * 8 * bpp))
            w[max(0, i - span) : i + span] = 0
    return out


def align(data, o, bpp, span=64):
    """`o` moved to where a tile starts: letters leave a row or column blank
    between them, so at the right phase the fewest touch an edge."""
    row = bpp
    best = None
    for k in range(8):
        a = o % (8 * bpp) + k * row
        a += (o - a) // (8 * bpp) * 8 * bpp
        if a < 0:
            a += 8 * bpp
        t = tiles(data[a : a + span * 8 * bpp], bpp)
        ink = t != t[0, 0, 0] if len(t) else t
        both = (ink[:, 0].any(1) & ink[:, 7].any(1)).mean()
        # Ink running from one tile into the next.
        cut = (ink[:-1, 7].any(1) & ink[1:, 0].any(1)).mean()
        q = (both + cut, a % (8 * bpp) != 0, k)
        if best is None or q < best[0]:
            best = (q, a)
    return best[1]


def sheet(t, scale=4, cols=16):
    rows = (len(t) + cols - 1) // cols
    c = 8 * scale + 6
    im = Image.new("L", (cols * c + 40, rows * c + 16), 90)
    d = ImageDraw.Draw(im)
    for x in range(cols):
        d.text((44 + x * c, 2), f"{x:X}", fill=255)
    for i, g in enumerate(t):
        v = np.unique(g)
        lut = {int(k): int(255 * j / max(len(v) - 1, 1)) for j, k in enumerate(v)}
        a = np.vectorize(lut.get)(g).astype(np.uint8)
        p = Image.fromarray(a).resize((8 * scale, 8 * scale), 0)
        im.paste(p, (40 + i % cols * c, 16 + i // cols * c))
        if i % cols == 0:
            d.text((2, 24 + i // cols * c), f"{i:03X}", fill=255)
    return im


def main():
    rom = open(sys.argv[1], "rb").read()
    out = sys.argv[2]
    top = int(sys.argv[sys.argv.index("--top") + 1]) if "--top" in sys.argv else 8
    os.makedirs(out, exist_ok=True)
    found = []
    for bpp in (4, 2, 1):
        found += [(s, None, o, bpp) for s, o in runs(rom, bpp, 48)]
    for p in pointers(rom):
        d = lz77(rom, p)
        if d:
            for bpp in (4, 2, 1):
                found += [(s, p, o, bpp) for s, o in runs(d, bpp, 48)]
    found.sort(key=lambda x: -x[0])
    # Again, slower, for the best: letters differ from each other, and keep
    # clear of the next tile.
    blocks = {}
    again = []
    for sc, blk, o, bpp in found[:400]:
        if blk is not None and blk not in blocks:
            blocks[blk] = lz77(rom, blk)
        data = rom if blk is None else blocks[blk]
        o = align(data, o, bpp)
        t = tiles(data[o : o + 48 * 8 * bpp], bpp)
        ink = (t != np.median(t[:, 7, 7]).astype(t.dtype)).reshape(len(t), 64)
        far = (ink[:, None] != ink[None]).sum(2) / np.maximum(ink.sum(1)[:, None] + ink.sum(1)[None], 1)
        g = ink.reshape(-1, 8, 8)
        both = (g[:, 0].any(1) & g[:, 7].any(1)).mean()
        side = (g[:, :, 0].any(1) & g[:, :, 7].any(1)).mean()
        again.append((score(t).mean() * min(1, far.mean() / 0.5) - both - side, blk, o, bpp))
    found = sorted(again, key=lambda x: -x[0])
    keep = []
    for f in found:
        # The same bytes read at another depth or shift is the same sheet.
        if all(g[1] != f[1] or abs(g[2] - f[2]) > 1536 for g in keep):
            keep.append(f)
    meta = []
    for k, (s, blk, o, bpp) in enumerate(keep[:top]):
        data = rom if blk is None else lz77(rom, blk)
        size = 8 * bpp
        a = max(o - 40 * size, o % size)
        t = tiles(data[a : a + 176 * size], bpp)
        sheet(t).save(f"{out}/sheet{k}.png")
        meta.append(dict(sheet=k, score=round(s, 2), block=blk and hex(BASE + blk),
                         start=hex(a if blk is not None else BASE + a), bpp=bpp, tiles=len(t)))
        print(meta[-1])
    json.dump(meta, open(f"{out}/sheets.json", "w"), indent=1)


if __name__ == "__main__":
    main()
