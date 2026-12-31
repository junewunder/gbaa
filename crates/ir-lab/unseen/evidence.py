"""What the code itself says of a claim, with no reader: widths and signs of
accesses, strides, steps, sizes asked of an allocator, extents, and what
other places pass or store. evidence() gives claim -> [for, against, why]."""
from cdecl import ctype


def evidence(trace, doc, own=None):
    out = {}

    def say(k, good, why):
        if k is None:
            return
        e = out.setdefault(k, [0, 0, set()])
        e[0 if good else 1] += 1
        if not good:
            e[2].add(why)

    def field(s, o):
        for q, t, _, b in doc.structs.get(s, (0, []))[1]:
            if q <= o < q + max(1, doc.size(t)) and not b:
                return q, t
        return None

    def origin(v):
        """The claim a pointer's type comes from."""
        if v[0] == "param":
            return ("param", v[1], v[2])
        if v[0] in ("global", "ret"):
            return (v[0], v[1])
        if v[0] == "field":
            f = field(v[1].removeprefix("struct "), v[2])
            return ("target", v[1].removeprefix("struct "), f[0]) if f else None
        return None

    def elem(t):
        while t and t[0] == "arr":
            t = t[1]
        return t

    def signs(k, t, sg):
        # A signed word is often read as unsigned: `0 <= x && x < n` is one
        # unsigned comparison.
        if t and t[0] == "int" and sg in ("s", "u") and not (sg == "u" and t[1] == 4 and t[2]):
            say(k, (sg == "s") == bool(t[2]), "sign")

    for f, d in trace["funs"].items():
        if own is not None and int(f) not in own:
            continue
        for x in d["seen"]:
            if x[0] == "access":
                w, store, lv, leaf, bits, via, base, c, ks, sg = x[3:]
                src, t = origin(via), ctype(base) if base else None
                e = elem(t)
                if lv:
                    s, o = lv[-1][0].removeprefix("struct "), lv[-1][1]
                    h, u = field(s, o), ctype(leaf) if leaf else None
                    say(src, True, "")
                    if h and u:
                        say(("field", s, h[0]), doc.size(u) == w, "width")
                        signs(("sign", s, h[0]), u, sg)
                    for k in ks:
                        if e and e[0] == "struct" and k == doc.size(e):
                            say(("size", e[1]), True, "")
                elif bits:
                    say(src, True, "")
                elif leaf is not None:
                    u = ctype(leaf)
                    good = doc.size(u) == w
                    say(src, good, "width")
                    if via[0] == "global" and not ks:
                        signs(("sign", "global", via[1]), u, sg)
                elif e and e[0] == "struct":
                    z = doc.size(e)
                    say(src, False, "no such field")
                    if z and any(k % z and z % k for k in ks):
                        say(("size", e[1]), False, "stride")
                    if not ks and t[0] != "arr" and not 0 <= c < z:
                        say(("size", e[1]), False, "past the end")
                    h = field(e[1], c % z if z else 0)
                    if h and doc.size(elem(h[1])) != w:
                        say(("field", e[1], h[0]), False, "width")
                elif e:
                    say(src, False, "width")
            elif x[0] == "step":
                t = elem(ctype(x[1]))
                if t and t[0] == "struct" and doc.size(t):
                    z = doc.size(t)
                    say(("size", t[1]), x[2] % z == 0, "step")
            elif x[0] == "put":
                _, _, at, place, p, const = x
                t = ctype(place)
                k = None
                if at:
                    s = at[0].removeprefix("struct ")
                    h = field(s, at[1])
                    k = ("target", s, h[0]) if h else None
                if t and t[0] == "ptr" and p:
                    say(k, elem(ctype(p)) == elem(t[1]), "stored pointer")
                elif t and t[0] == "ptr" and const and const < 0x02000000:
                    say(k, False, "stored number")
                elif t and t[0] == "int" and p:
                    say(k and ("field",) + k[1:], False, "stored pointer")
                elif t and t[0] == "int" and const is not None and const >= 0x80000000 and k:
                    say(("sign",) + k[1:], bool(t[2]), "stored negative")
            elif x[0] == "arg":
                _, _, callee, i, p, const, width = x
                t = doc.params.get((callee, i))
                k = ("param", callee, i)
                if t and t[0] == "ptr":
                    if p:
                        a, b = elem(ctype(p)), elem(t[1])
                        if b and a:
                            say(k, a == b, "passed pointer")
                    elif const and const < 0x02000000:
                        say(k, False, "passed number")
                elif t and t[0] == "int":
                    if p:
                        say(k, False, "passed pointer")
                    elif width:
                        say(k, width <= 8 * t[1], "passed width")
                    elif const is not None and t[1] < 4 and const >> 8 * t[1] and const < 0x80000000:
                        say(k, False, "passed number")
    # What was asked of an allocator, for what it returns then.
    for (f, i, v), t in doc.cases.items():
        if t and t[0] == "ptr" and t[1] and t[1][0] == "struct" and v < 0x10000:
            z = doc.size(t[1])
            say(("size", t[1][1]), z <= v < z + 4, "allocated")
    # Two globals can't share bytes.
    gs = sorted((a, doc.size(t)) for a, t in doc.globals.items())
    for (a, n), (b, m) in zip(gs, gs[1:]):
        if n > 0 and m > 0 and a + n > b:
            say(("global", a), False, "overlap")
            say(("global", b), False, "overlap")
    return out


def verdict(ev, k):
    """"against" unless clearly more places speak for it."""
    good, bad, _ = ev.get(k, (0, 0, ()))
    return "against" if bad and bad >= good else "for" if good else "silent"
