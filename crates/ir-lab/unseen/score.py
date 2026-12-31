#!/usr/bin/env python3
"""Scores facts against debug info: score.py ROOT ROUND PROGRAM..

ROOT holds each program's names file and its `trace` with the true types
(PROGRAM.truth.json) and with none (PROGRAM.rules.json); ROUND holds
PROGRAM.N.json, an agent's facts after the rules carried them on."""
import collections, glob, json, sys
from cdecl import Doc, ctype, facts, names


def accesses(trace, own):
    """(function, address, nth there) -> (width, store, levels, rest)."""
    out = {}
    for k, f in trace["funs"].items():
        if int(k) not in own:
            continue
        for x in f["seen"]:
            if x[0] == "access":
                out[int(k), x[1], x[2]] = x[3:]
    return out


def levels(a, doc):
    """The structs an access is in, outermost first, and how far into each. An
    access that is no field by itself (a bitfield's unit) is in what its
    pointer points to."""
    w, _, ls, ty, bits, _, base, c, ks, _ = a
    if ls:
        return [(n.removeprefix("struct "), o) for n, o in ls]
    t = ctype(base) if base else None
    while t and t[0] == "arr":
        c %= max(1, doc.size(t[1]))
        t = t[1]
    if t and t[0] == "struct" and 0 <= c < doc.size(t) and any(
        b and o <= c < o + 4 for o, _, _, b in doc.structs.get(t[1], (0, []))[1]
    ):
        return [(t[1], c)]
    return []


def point(t):
    return t[1] if t and t[0] == "ptr" else None


def elem(t):
    while t and t[0] == "arr":
        t = t[1]
    return t


def match(pred, truth, pa, ta):
    """Which true struct each claimed one stands for, one to one: by the
    accesses, parameters, results and globals they share."""
    votes = collections.Counter()
    for k, a in ta.items():
        if k in pa and pa[k][0] == a[0]:
            for n, o in levels(pa[k], pred):
                for m, q in levels(a, truth):
                    if o == q:
                        votes[n, m] += 1
    for a, b in ((pred.params, truth.params), (pred.rets, truth.rets), (pred.globals, truth.globals)):
        for k in a.keys() & b.keys():
            x, y = elem(a[k]), elem(b[k])
            while x and y and x[0] == y[0] == "ptr":
                x, y = elem(x[1]), elem(y[1])
            if x and y and x[0] == y[0] == "struct":
                votes[x[1], y[1]] += 1
    to, used = {}, set()
    near = lambda p: abs(pred.structs.get(p[0], (0,))[0] - truth.structs.get(p[1], (0,))[0])
    for (n, m), _ in sorted(votes.items(), key=lambda v: (-v[1], near(v[0]), v[0])):
        if n not in to and m not in used and m in truth.structs:
            to[n] = m
            used.add(m)
    return to


def flat(t):
    """`u8 [4][8]` as `u8 [32]`: a claim has no way to say the first."""
    while t and t[0] == "arr" and t[1] and t[1][0] == "arr":
        t = ("arr", t[1][1], t[2] * t[1][2])
    return t


def same(p, t, to):
    """Whether a claimed type is the true one: "right", "wrong", None where the
    truth doesn't say, "sign" if only the sign is wrong, "vague" for a word or
    `void *` where there is a pointer."""
    p, t = flat(p), flat(t)
    if t is None or t[0] == "void" or p is None:
        return None
    if t[0] == "ptr" and (t[1] is None or t[1][0] == "void"):
        return None
    if t[0] == "ptr" and (p == ("ptr", ("void",)) or p == ("int", 4, 0)):
        return "vague"
    if p[0] != t[0]:
        return "wrong"
    if p[0] == "int":
        return "wrong" if p[1] != t[1] else "right" if p[2] == t[2] else "sign"
    if p[0] == "struct":
        return "right" if to.get(p[1]) == t[1] else "wrong"
    if p[0] == "ptr":
        a, b = p[1], t[1]
        if b[0] == "struct" and a and a[0] != "struct":  # its first member
            return "wrong"
        r = same(a, b, to) if b[0] != "fn" else ("right" if a and a[0] == "fn" else "wrong")
        return "wrong" if r == "vague" else r
    if p[0] == "arr":
        r = same(p[1], t[1], to)
        return r if t[2] in (0, p[2]) or r == "wrong" else "wrong"
    return "right"


def unjudged(pred, truth, to, pa, ta):
    """Claimed structs that stand for no true one because the debug info says
    nothing where they are used (an untyped cast, a nameless struct)."""
    out = set(pred.structs) - set(to)
    for k, a in pa.items():
        if k in ta and (ta[k][2] or ta[k][3]):
            out -= {n for n, _ in levels(a, pred)}
    for a, b in ((pred.params, truth.params), (pred.rets, truth.rets), (pred.globals, truth.globals)):
        for k, t in a.items():
            if b.get(k) and b[k] != ("ptr", ("void",)):
                while t and t[0] in ("ptr", "arr"):
                    t = t[1]
                if t and t[0] == "struct":
                    out.discard(t[1])
    return out


def claims(pred, truth, to, skip=()):
    """Every claim of a doc and its verdict: a dict from a key that names
    the place to (kind, verdict)."""
    out = {}
    for n, (size, fs) in pred.structs.items():
        if n in skip:
            continue
        m = to.get(n)
        tl = {}
        if m:
            for o, t, b in truth.leaves(("struct", m)):
                tl[(o * 8 + b[0], b[1]) if b else (o, truth.size(t), 0)] = t
            out["size", n] = ("size", "right" if size == truth.structs[m][0] else "wrong")
        for o, t, _, b in fs:
            k = ("field", n, o) + ((b[0],) if b else ())
            if not m:
                out[k] = ("field", "wrong")
                continue
            if b:
                out[k] = ("field", "right" if (o * 8 + b[0], b[1]) in tl else "wrong")
                continue
            ls = pred.leaves(t, o)
            hit = [tl.get((x * 8 + q[0], q[1]) if q else (x, pred.size(u), 0)) for x, u, q in ls]
            if not ls or None in hit:
                out[k] = ("field", "wrong")
                continue
            out[k] = ("field", "right")
            v = [same(u, h, to) for (_, u, _), h in zip(ls, hit)]
            u, h = ls[0][1], hit[0]
            if h[0] == "int" and u[0] == "int":
                out[("sign",) + k[1:]] = ("sign", "right" if v[0] == "right" else "wrong")
            elif h[0] == "ptr" or u[0] == "ptr":
                x = "wrong" if "wrong" in v else v[0]
                if x:
                    out[("target",) + k[1:]] = ("target", "wrong" if x == "sign" else x)
    for kind, a, b in (("param", pred.params, truth.params), ("ret", pred.rets, truth.rets), ("global", pred.globals, truth.globals)):
        for k, t in a.items():
            if k not in b:
                continue
            if kind == "ret" and b[k] == ("void",) and t != ("void",):
                continue
            v = same(t, b[k], to)
            if v is None:
                continue
            k = k if isinstance(k, tuple) else (k,)
            out[(kind,) + k] = (kind, "right" if v == "sign" else v)
            if v in ("right", "sign") and t[0] == "int":
                out[("sign", kind) + k] = ("sign", "right" if v == "right" else "wrong")
    return out


class Program:
    def __init__(self, root, n):
        self.name = n
        self.truth, self.own = names(f"{root}/{n}.toml")
        t = json.load(open(f"{root}/{n}.truth.json"))
        # What the rules carry from the true types is true too (an
        # allocation's type, by what it is returned or stored as).
        self.ta = accesses(t, self.own)
        self.true_levels = {k: l for k, a in self.ta.items() if (l := [x for x in levels(a, self.truth) if x[0] in self.truth.structs])}
        self.touched = set()
        for ls in self.true_levels.values():
            m, o = ls[-1]
            for q, u, name, b in self.truth.structs[m][1]:
                if q <= o < q + max(1, self.truth.size(u)):
                    self.touched.add((m, q))
        self.rules = json.load(open(f"{root}/{n}.rules.json"))

    def score(self, trace):
        d = facts(trace["doc"])
        pa = accesses(trace, self.own)
        to = match(d, self.truth, pa, self.ta)
        self.to, self.doc, self.pa = to, d, pa
        r = collections.Counter()
        self.acc = {}
        for k, ls in self.true_levels.items():
            r["access all"] += 1
            p = levels(pa[k], d) if k in pa else []
            ok = any(to.get(n) == m and o == q for n, o in p for m, q in ls)
            self.acc[k] = "right" if ok else "wrong" if p else "none"
            r["access " + self.acc[k]] += 1
        self.skip = unjudged(d, self.truth, to, pa, self.ta)
        self.claims = claims(d, self.truth, to, self.skip)
        r["unjudged"] = sum(len(d.structs[n][1]) for n in self.skip)
        # A rule's plain word or byte claims a width, not a sign.
        self.given = facts(trace["given"])
        for k in [k for k in self.claims if k[0] == "sign"]:
            g = self.given
            at = {"param": (g.params, k[2:]), "ret": (g.rets, k[-1]), "global": (g.globals, k[-1])}.get(k[1])
            if at and at[1] not in at[0] or not at and k[1] not in g.structs:
                del self.claims[k]
        for kind, v in self.claims.values():
            r[f"{kind} {v}"] += 1
        got = {(to[n], o) for n in to for o, *_ in self.truth.structs[to[n]][1]
               if any(k[0] == "field" and k[1] == n and v[1] == "right" and o <= k[2] < o + max(1, self.fsize(to[n], o))
                      for k, v in self.claims.items())}
        r["fields used"] = len(self.touched)
        r["fields found"] = len(self.touched & got)
        ps = [k for k, t in self.truth.params.items() if k[0] in self.own and t and t != ("ptr", ("void",))]
        r["params all"] = len(ps)
        r["params found"] = sum(self.claims.get(("param",) + k, (0, 0))[1] == "right" for k in ps)
        r["spots"] = trace["spots"]
        return r

    def fsize(self, m, o):
        return next(self.truth.size(u) for q, u, *_ in self.truth.structs[m][1] if q == o)


def pct(a, b):
    return f"{100 * a / b:5.1f}" if b else "    -"


def line(r):
    p = lambda k: pct(r[k + " right"], r[k + " right"] + r[k + " wrong"]) + f" ({r[k + ' right'] + r[k + ' wrong']})"
    return (f"access {pct(r['access right'], r['access all'])} wrong {pct(r['access wrong'], r['access all'])} | field {p('field')} "
            f"found {pct(r['fields found'], r['fields used'])} sign {p('sign')} target {p('target')} size {p('size')} | "
            f"param {p('param')} found {pct(r['params found'], r['params all'])} ret {p('ret')} global {p('global')} | stuck {r['spots']} unjudged {r['unjudged']}")


KINDS = ["field", "param", "sign", "target", "size", "ret", "global"]


def mean(rows):
    """Pooled counts: each agent's shares over all sets, then their mean."""
    out = collections.Counter()
    for r in rows:
        out.update(r)
    return out


if __name__ == "__main__":
    root, rnd, *ps = [a for a in sys.argv[1:] if a != "-v"]
    pool, rules = collections.defaultdict(list), []
    for n in ps:
        p = Program(root, n)
        print(f"{n}: {len(p.own)} functions, {len(p.true_levels)} struct accesses, {len(p.touched)} fields used")
        rules.append(p.score(p.rules))
        print("  rules", line(rules[-1]))
        for f in sorted(glob.glob(f"{rnd}/{n}.*.json")):
            i = f.split(".")[-2]
            r = p.score(json.load(open(f)))
            pool[i].append(r)
            print("     ", i, line(r))
            if "-v" in sys.argv:
                bad = [" ".join(map(str, k)) for k, v in p.claims.items() if v[1] == "wrong"]
                print("        wrong:", "; ".join(bad)[:600])
    print("all")
    print("  rules", line(mean(rules)))
    for i, rs in pool.items():
        print("     ", i, line(mean(rs)))
