"""C types, facts files and names files, for score.py."""
import re, tomllib

INT = {"u8": (1, 0), "s8": (1, 1), "u16": (2, 0), "s16": (2, 1), "u32": (4, 0), "s32": (4, 1),
       "int": (4, 1), "unsigned int": (4, 0), "unsigned": (4, 0), "short": (2, 1),
       "unsigned short": (2, 0), "char": (1, 0), "unsigned char": (1, 0), "signed char": (1, 1),
       "long": (4, 1), "unsigned long": (4, 0), "vu16": (2, 0), "vu8": (1, 0), "vu32": (4, 0),
       "short unsigned int": (2, 0), "short int": (2, 1), "long unsigned int": (4, 0), "long int": (4, 1)}


def ctype(t):
    """A type as ("int", size, signed), ("ptr", T), ("arr", T, n), ("struct",
    name), ("fn",), ("void",) or None (nothing known)."""
    t = " ".join(w for w in re.sub(r"([*()\[\]])", r" \1 ", t).split() if w not in ("const", "volatile", "static"))
    if not t or "..." in t:
        return None
    m = re.match(r"(.*?)\( \*(( \[ (\d+) \])?) \) (\(.*|\[.*)$", t)
    if m:
        if m[5].startswith("["):  # `u16 (*)[8]`
            return ("ptr", ctype(m[1] + m[5]))
        p = ("ptr", ("fn",))
        n = m[4] or (re.search(r"\) \[ (\d+) \]$", t) or [None, None])[1]
        return ("arr", p, int(n)) if n else p
    dims = [int(x or 0) for x in re.findall(r"\[ (\d*) ?\]", t)]
    t = re.sub(r"\s*\[ \d* ?\]", "", t).strip()
    stars = t.count("*")
    t = t.replace("*", "").strip()
    if t in INT:
        r = ("int",) + INT[t]
    elif t == "void":
        r = ("void",)
    elif "<anon>" in t:
        return None
    else:
        r = ("struct", t.removeprefix("struct ").removeprefix("union ").strip())
    for _ in range(stars):
        r = ("ptr", r)
    for n in reversed(dims):
        r = ("arr", r, n)
    return r


class Doc:
    """structs: name -> (size, [(offset, type, name, bits or None)])."""

    def __init__(self):
        self.structs, self.globals, self.params, self.rets = {}, {}, {}, {}
        self.values, self.cases, self.guess = {}, {}, set()

    def size(self, t):
        if t is None or t[0] == "void":
            return 0
        return {"int": lambda: t[1], "ptr": lambda: 4, "arr": lambda: self.size(t[1]) * t[2],
                "struct": lambda: self.structs.get(t[1], (0,))[0], "fn": lambda: 0}[t[0]]()

    def leaves(self, t, at=0, out=None):
        """Every scalar in a type: (offset, type, bits)."""
        out = [] if out is None else out
        if t is None or len(out) > 4000:
            return out
        if t[0] == "arr":
            n = self.size(t[1])
            for i in range(t[2] if n else 0):
                self.leaves(t[1], at + i * n, out)
        elif t[0] == "struct":
            for o, u, _, b in self.structs.get(t[1], (0, []))[1]:
                if b:
                    out.append((at + o, u, tuple(b)))
                else:
                    self.leaves(u, at + o, out)
        else:
            out.append((at, t, None))
        return out


def num(s):
    return int(s, 0)


def facts(text):
    """A facts file. `guess` holds the lines marked so."""
    d, cur = Doc(), None
    for l in text.splitlines():
        g, l = "guess" in l.partition("#")[2], l.partition("#")[0]
        w = l.split()
        if not w or w[0] in ("end", "```"):
            continue
        try:
            if l[0].isspace() and cur:
                name = w[-1].lstrip("*")  # `struct A *next`
                w[-1:] = ["*" * (len(w[-1]) - len(name)), name]
                name, *b = name.split(":")
                d.structs[cur][1].append((num(w[0]), ctype(" ".join(w[1:-1])), name, [int(x) for x in b] or None))
                if g:
                    d.guess.add(("field", cur, num(w[0])))
                continue
            cur = None
            f = lambda i: num("0x" + w[i][2:]) if w[i].startswith("f_") else None
            if w[0] == "struct":
                cur = " ".join(w[1:-1]).removeprefix("struct ")
                d.structs[cur] = (num(w[-1]), [])
                k = ("struct", cur)
            elif w[0] == "global":
                k = ("global", num(w[1]))
                d.globals[k[1]] = ctype(" ".join(w[3:]))
            elif w[0] == "param":
                k = ("param", f(1), num(w[2]))
                d.params[k[1:]] = ctype(" ".join(w[4:]))
            elif w[0] == "ret":
                k = ("ret", f(1))
                d.rets[k[1]] = ctype(" ".join(w[2:]))
            elif w[0] == "value":
                k = ("value", f(1), int(w[2][1:]))
                d.values[k[1:]] = ctype(" ".join(w[3:]))
            elif w[0] == "case":
                k = ("case", f(1), num(w[2]), num(w[3]))
                d.cases[k[1:]] = ctype(" ".join(w[4:]))
            else:
                continue
            if g:
                d.guess.add(k)
        except (ValueError, IndexError):
            pass
    return d


def proto(p):
    """A prototype's result and parameters."""
    m = re.match(r"(.*?)([\w.]+)\((.*)\)$", p)
    ps, depth, cur = [], 0, ""
    for c in m[3]:
        if c == "," and depth == 0:
            ps.append(cur)
            cur = ""
            continue
        depth += (c in "([") - (c in ")]")
        cur += c
    ps.append(cur)
    out = []
    for q in ps:
        q = q.strip()
        if q in ("", "void"):
            continue
        if "(*" in q:
            out.append(("ptr", ("fn",)))
            continue
        arr = "[" in q
        q = re.sub(r"\[.*?\]", "", q)
        t = ctype(re.sub(r"\b\w+$", "", q) or q)
        out.append(("ptr", t) if arr else t)
    return ctype(m[1]), out


def names(path):
    """A names file, and its functions that are the program's own."""
    t = tomllib.load(open(path, "rb"))
    d, own = Doc(), {}
    for n, s in t["types"].items() if "types" in t else []:
        n = n.removeprefix("struct ")
        d.structs[n] = (s["size"], [(f["off"], ctype(f["type"]), f["name"], f.get("bits")) for f in s.get("fields", [])])
    for k, g in t.get("data", {}).items():
        if g.get("type"):
            d.globals[int(k, 0)] = ctype(g["type"])
    for k, f in t["functions"].items():
        if "c/common" in f.get("src", "c/common") or "proto" not in f:
            continue
        k = int(k, 0)
        own[k] = f["name"]
        # A compiler's clone, or an inlined original: no types to compare.
        if "." in f["name"] or f["proto"].startswith("void ("):
            continue
        r, ps = proto(f["proto"])
        i = 0
        if r and r[0] == "struct" and d.size(r) > 4:  # returned through a pointer
            d.params[k, 0] = ("ptr", r)
            i, r = 1, ("void",)
        d.rets[k] = r
        for p in ps:
            d.params[k, i] = p
            i += max(1, (d.size(p) + 3) // 4) if p and p[0] == "struct" else 1
    return d, own
