#!/usr/bin/env python3
"""agree.py ROOT ROUND PROGRAM.. [-v]: how right a claim is by how many of the
agents that answered apart from each other make it too. The agents' structs
are laid side by side by where they are used; the truth is only the judge."""
import collections, glob, itertools, json, sys
from cdecl import facts
from evidence import evidence, verdict
from score import KINDS, Program, accesses, claims, levels, match, pct


class Agent:
    def __init__(self, trace, own):
        self.trace, self.doc = trace, facts(trace["doc"])
        self.given = facts(trace["given"])
        self.acc = accesses(trace, own)
        self.lv = {k: levels(a, self.doc) for k, a in self.acc.items()}


def said(g, k):
    """Whether a sign was given, not only carried on by a rule as a plain word."""
    if k[0] != "sign":
        return True
    at = {"param": (g.params, k[2:]), "ret": (g.rets, k[-1]), "global": (g.globals, k[-1])}.get(k[1])
    return at[1] in at[0] if at else k[1] in g.structs


def votes(a, b):
    """What agent B says of A's claims: "right" for alike, "wrong" for
    otherwise; nothing where B has no word on it."""
    to = match(a.doc, b.doc, a.acc, b.acc)
    out = {}
    for k, (_, v) in claims(a.doc, b.doc, to).items():
        if k[0] in ("field", "size") and k[1] not in to:
            continue
        if k[0] == "field" and v == "wrong":
            t = next(t for o, t, _, x in a.doc.structs[k[1]][1] if (o,) + ((x[0],) if x else ()) == k[2:])
            n = max(1, a.doc.size(t))
            if not any(k[2] < o + max(1, b.doc.size(u)) and o < k[2] + n for o, u, *_ in b.doc.structs[to[k[1]]][1]):
                continue
        if k[0] == "sign":
            j = (k[0], to[k[1]]) + k[2:] if k[1] in to else k
            if not said(b.given, j):
                continue
        if v != "vague":
            out[k] = v
    acc = {}
    for k, l in a.lv.items():
        if l and b.lv.get(k):
            acc[k] = "right" if any(to.get(n) == m and o == q for n, o in l for m, q in b.lv[k]) else "wrong"
    return out, acc


def tally(p, me, others, ev):
    """Counts for one agent's claims beside the others'."""
    c = collections.Counter()
    p.score(me.trace)
    vs = [me.votes[id(b)] for b in others]
    n = len(others)
    sure = set()
    for k, (kind, v) in p.claims.items():
        if v not in ("right", "wrong"):
            continue
        yes = sum(x[0].get(k) == "right" for x in vs)
        no = sum(x[0].get(k) == "wrong" for x in vs)
        b = "all" if yes == n else "most" if 2 * (yes + 1) > n + 1 else "split" if no else "alone"
        x = verdict(ev, k)
        for q in (b, f"{kind} {b}", f"ev {x}", f"{b} ev {x}", f"{kind} ev {x}", f"no {min(no, 2)}"):
            c[q, v] += 1
        # The rule: all alike, not contradicted, sizes and globals shown.
        ok = b == "all" and x != "against" and (x == "for" or kind not in ("size", "global"))
        c["rule " + ("takes" if ok else "leaves"), v] += 1
        c[f"rule takes {kind}" if ok else f"rule leaves {kind}", v] += 1
        c["one agent", v] += 1
        c["one agent, not contradicted", v] += x != "against"
        c["flagged by votes", v] += no > yes
        c["flagged by the code", v] += x == "against"
        c["flagged by either", v] += no > yes or x == "against"
        c["claims", v] += 1
        if ok:
            sure.add(k)
        if v == "wrong":
            me.shared[k] = b, x
    for k, l in p.true_levels.items():
        c["access", "of"] += 1
        # An access is known if the field and the struct's use there are taken.
        c["access", "sure"] += any(("field", n, q) + ((b[0],) if b else ()) in sure and p.acc[k] == "right"
                                   for n, o in me.lv.get(k, []) for q, t, _, b in me.doc.structs.get(n, (0, []))[1]
                                   if q <= o < q + max(1, me.doc.size(t)))
        yes = sum(x[1].get(k) == "right" for x in vs)
        no = sum(x[1].get(k) == "wrong" for x in vs)
        if p.acc[k] != "none":
            b = "all" if yes == n else "most" if 2 * (yes + 1) > n + 1 else "split" if no else "alone"
            c["access " + b, p.acc[k]] += 1
    ok = {(p.to[k[1]], k[2]) for k in sure if k[0] == "field" and p.claims[k][1] == "right"}
    c["fields", "of"] = len(p.touched)
    for m, o in p.touched:
        z = max(1, p.fsize(m, o))
        c["fields", "sure"] += any(s == m and o <= q < o + z for s, q in ok)
    ps = [k for k, t in p.truth.params.items() if k[0] in p.own and t and t != ("ptr", ("void",))]
    c["params", "of"] = len(ps)
    c["params", "sure"] = sum(("param",) + k in sure and p.claims[("param",) + k][1] == "right" for k in ps) if ps else 0
    return c


def load(root, rnd, n):
    p = Program(root, n)
    ags = [Agent(json.load(open(f)), p.own) for f in sorted(glob.glob(f"{rnd}/{n}.*.json"))]
    for a in ags:
        a.shared = {}
        a.votes = {id(b): votes(a, b) for b in ags if b is not a}
        a.ev = evidence(a.trace, a.doc, p.own)
    return p, ags


def show(c, name, *keys):
    for k in keys:
        r, w = c[k, "right"], c[k, "wrong"]
        if r + w:
            print(f"  {name}{k:<24} right {pct(r, r + w)} of {r + w}")


if __name__ == "__main__":
    root, rnd, *ps = [a for a in sys.argv[1:] if a != "-v"]
    tot = collections.defaultdict(collections.Counter)
    for n in ps:
        p, ags = load(root, rnd, n)
        ns = range(2, len(ags) + 1)
        for size in ns:
            for s in itertools.combinations(ags, size):
                for a in s:
                    c = tally(p, a, [b for b in s if b is not a], a.ev)
                    tot[size].update(c)
                    if size == len(ags):
                        tot[n].update(c)
        if "-v" in sys.argv:
            bad = collections.Counter((k, *v) for a in ags for k, v in a.shared.items())
            for (k, b, x), i in sorted(bad.items(), key=lambda x: -x[1]):
                print(n, k, b, "evidence", x, "x", i)
    B = ("all", "most", "split", "alone")
    for t in (*ns, *ps):
        c = tot[t]
        print(f"== {t}" + (" agents" if isinstance(t, int) else ""))
        show(c, "", *B)
        show(c, "", *("access " + b for b in B))
        print(f"  alike in all and right: accesses {pct(c['access all', 'right'], c['access', 'of'])}; the rule takes right: accesses {pct(c['access', 'sure'], c['access', 'of'])}  fields {pct(c['fields', 'sure'], c['fields', 'of'])}  params {pct(c['params', 'sure'], c['params', 'of'])}")
        show(c, "", "one agent", "one agent, not contradicted", "rule takes", "rule leaves")
        for v in ("right", "wrong"):
            print(f"  {v} claims flagged: votes {pct(c['flagged by votes', v], c['claims', v])} code {pct(c['flagged by the code', v], c['claims', v])} either {pct(c['flagged by either', v], c['claims', v])} of {c['claims', v]}")
        if t == max(ns):
            show(c, "", *(f"rule takes {k}" for k in KINDS))
            show(c, "", *(f"{k} {b}" for k in KINDS for b in B))
            show(c, "", *(f"ev {x}" for x in ("for", "silent", "against")), *(f"{b} ev {x}" for b in B for x in ("for", "silent", "against")), *(f"{k} ev {x}" for k in KINDS for x in ("for", "silent", "against")))
