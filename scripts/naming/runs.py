#!/usr/bin/env python3
"""runs.py PLAY.tsv IDLE.tsv OUT.json: what `ir-lab trace` saw, one line a function."""
import json, sys
rd = lambda p: {l.split("\t")[0]: l.rstrip("\n").split("\t", 1)[1] for l in open(p) if "\t" in l}
p, q = rd(sys.argv[1]), rd(sys.argv[2])
json.dump({k: f"with buttons pressed: {p.get(k, 'never ran')} | left alone: {q[k].split(';')[0] if k in q else 'never ran'}" for k in {*p, *q}}, open(sys.argv[3], "w"))
print(len(p), len(q))
