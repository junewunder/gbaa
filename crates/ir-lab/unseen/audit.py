#!/usr/bin/env python3
"""Whether the answerers kept to their files: audit.py TRANSCRIPTS FOLDER.
Every tool call of each agent whose prompt names a folder in FOLDER; prints
those that touch anything outside its own."""
import collections, glob, json, re, sys

seen, bad, n = collections.Counter(), 0, 0
for p in glob.glob(sys.argv[1] + "/*.jsonl"):
    own = None
    for l in open(p):
        d = json.loads(l)
        c = d.get("message", {}).get("content")
        if own is None and d.get("type") == "user":
            t = c if isinstance(c, str) else json.dumps(c)
            m = re.search(re.escape(sys.argv[2]) + r"/(\w+)/", t)
            if not m:
                break
            own, n = m[0], n + 1
        for b in c if isinstance(c, list) else []:
            if b.get("type") == "tool_use":
                seen[b["name"]] += 1
                f = b["input"].get("file_path", "")
                if b["name"] not in ("Read", "Write", "Edit") or not f.startswith(own):
                    bad += 1
                    print(own, b["name"], json.dumps(b["input"])[:200])
print(f"{n} agents, calls {dict(seen)}, {bad} outside their folder")
