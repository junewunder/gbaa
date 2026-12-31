#!/usr/bin/env python3
"""Right facts made wrong one at a time, and what catches them.
plant.py make ROOT ROUND OUT EACH PROGRAM..: facts files and a job list for
`ir-lab trace` per program (OUT/PROGRAM.jobs), at most EACH an agent;
plant.py score ROOT ROUND OUT PROGRAM..: after the traces are made."""
import collections, json, os, random, re, sys
from agree import Agent, load, votes
from cdecl import facts
from evidence import evidence, verdict
from score import claims, pct

WIDTH = {"u8": "u16", "s8": "s16", "u16": "u8", "s16": "s8", "u32": "u16", "s32": "s16"}
SIGN = {"u8": "s8", "s8": "u8", "u16": "s16", "s16": "u16", "u32": "s32", "s32": "u32"}
SIZE = {"u8": 1, "s8": 1, "u16": 2, "s16": 2, "u32": 4, "s32": 4}


def others(t, structs):
    """The same type of another struct, or bare bytes."""
    m = re.match(r"(struct \w+)( \*+| *\[\d+\])$", t)
    return [(x + m[2]) for x in structs if x != m[1]] + (["u8" + m[2]] if "*" in m[2] else []) if m else []


def plants(text, rng):
    """(kind, claim key, text) for every way to make one fact wrong."""
    lines = text.split("\n")
    structs = [" ".join(l.split()[:2]) for l in lines if l.startswith("struct ")]
    cur = None
    for i, l in enumerate(lines):
        w = l.split()
        if not w:
            continue
        put = lambda new: "\n".join(lines[:i] + ([new] if new else []) + lines[i + 1 :])
        if l[0].isspace():
            o, t, name = int(w[0], 0), " ".join(w[1:-1]), w[-1]
            if ":" in name:
                continue
            made = lambda t, o=o: put(f"  {o} {t} {name}")
            if t in WIDTH:
                yield "field width", ("field", cur, o), made(WIDTH[t])
                yield "field sign", ("sign", cur, o), made(SIGN[t])
                yield "field moved", ("field", cur, o + SIZE[t]), made(t, o + SIZE[t])
            elif x := others(t, structs):
                yield "field target", ("target", cur, o), made(rng.choice(x))
            continue
        if w[0] == "struct":
            cur = w[1]
            n = int(w[-1], 0)
            yield "struct size", ("size", cur), put(f"struct {cur} {n + rng.choice([-4, 4]) if n > 4 else n + 4}")
            continue
        n = {"param": 4, "ret": 2, "global": 3}.get(w[0])
        if not n:
            continue
        head, t = " ".join(w[:n]), " ".join(w[n:])
        key = {"param": lambda: ("param", int(w[1][2:], 16), int(w[2])), "ret": lambda: ("ret", int(w[1][2:], 16)), "global": lambda: ("global", int(w[1], 0))}[w[0]]()
        if t in WIDTH:
            yield w[0] + " width", key, put(f"{head} {WIDTH[t]}")
            yield w[0] + " sign", ("sign",) + key, put(f"{head} {SIGN[t]}")
        elif x := others(t, structs):
            yield w[0] + " target", key, put(f"{head} {rng.choice(x)}")


def make(root, rnd, out, each, ps):
    os.makedirs(out, exist_ok=True)
    for n in ps:
        p, ags = load(root, rnd, n)
        jobs, meta = [], []
        for i, a in enumerate(ags[:2]):
            rng = random.Random(f"{n}{i}")
            p.score(a.trace)
            to, base = p.to, {k: v[1] for k, v in p.claims.items()}
            ref = f"{out}/{n}.{i}.ref"
            open(ref, "w").write(a.trace["given"])
            by = collections.defaultdict(list)
            for kind, k, text in plants(a.trace["given"], rng):
                was = ("field", k[1], None) if kind == "field moved" else k
                if was[-1] is not None and base.get(was) != "right":
                    continue
                if claims(facts(text), p.truth, to).get(k, (0, 0))[1] == "wrong":
                    by[kind].append((kind, k, text))
            # Every kind in turn, so that none crowds out the others.
            for x in by.values():
                rng.shuffle(x)
            pick = []
            while len(pick) < each and any(by.values()):
                pick += [x.pop() for x in by.values() if x]
            for j, (kind, k, text) in enumerate(pick[:each]):
                f = f"{out}/{n}.{i}.{j}"
                open(f + ".facts", "w").write(text)
                jobs.append(f"{ref} {f}.facts {f}.json")
                meta.append([i, kind, k, f + ".json"])
        open(f"{out}/{n}.jobs", "w").write("\n".join(jobs) + "\n")
        json.dump(meta, open(f"{out}/{n}.meta", "w"))
        print(n, len(jobs))


def score(root, rnd, out, ps):
    tot, kinds, left = collections.Counter(), collections.defaultdict(collections.Counter), []
    for n in ps:
        p, ags = load(root, rnd, n)
        for i, kind, k, f in json.load(open(f"{out}/{n}.meta")):
            k, me = tuple(k), ags[i]
            t = json.load(open(f))
            c = collections.Counter(planted=1)
            if not t["changed"]:
                c["prints the same"] = 1
            elif t["caught"]:
                c["behaviour differs"] = 1
            elif t["spots"] > t["spots_ref"]:
                c["more stuck"] = 1
            else:
                c["silent"] = 1
                bad = Agent(t, p.own)
                vs = [votes(bad, b)[0] for b in ags if b is not me]
                yes, no = (sum(v.get(k) == x for v in vs) for x in ("right", "wrong"))
                ev = evidence(t, bad.doc, p.own)
                here = verdict(ev, k) == "against"
                was = {x for x in me.ev if verdict(me.ev, x) == "against"}
                new = here or any(verdict(ev, x) == "against" and x not in was for x in ev)
                c["votes"] = no > yes
                c["code"] = here
                c["votes or code"] = no > yes or here
                c["code, anywhere"] = new
                c["votes or code, anywhere"] = no > yes or new
                # As if only one other agent had answered: the mean over them.
                c["one other"], c["asked"] = sum(v.get(k) == "wrong" for v in vs), len(vs)
                c["the rule lets in"] = yes == len(vs) and not here
                if not (no > yes or here):
                    left.append((n, kind, k, yes, no))
            tot += c
            kinds[kind] += c
            kinds[n] += c
    for name, c in [*sorted(kinds.items()), ("all", tot)]:
        s = c["silent"]
        print(f"{name:<14} planted {c['planted']:>3} same print {c['prints the same']:>3} behaviour {c['behaviour differs']:>3} stuck {c['more stuck']:>3} silent {s:>3} | caught by votes {pct(c['votes'], s)} code {pct(c['code'], s)} either {pct(c['votes or code'], s)} | code anywhere {pct(c['code, anywhere'], s)} with votes {pct(c['votes or code, anywhere'], s)} | one other agent {pct(c["asked"] and c["one other"], c["asked"])} | rule lets in {c['the rule lets in']}")
    print("not caught:", *left, sep="\n  ")


if __name__ == "__main__":
    cmd, root, rnd, out, *rest = sys.argv[1:]
    make(root, rnd, out, int(rest[0]), rest[1:]) if cmd == "make" else score(root, rnd, out, rest)
