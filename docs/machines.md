# Machines

The only place facts about this factory's machines live: which machines run
it, how many lanes each runs, the account each app runs under, and what each
machine can do. Every other doc points here instead of restating them. When
the owner says anything about a machine or an account, it goes in here and
is committed before anything else happens. Details that stay out of git
are in `docs/machines.private.md`.

## Lanes

The harness runs on one machine at a time: `gbaa up --lanes N` there. What
its jobs share is that machine's `~/.config/wf/machine.toml` (the memory
kept back, and the `heavy` slot's capacity; `gbaa job room` shows both).

| Machine | Lanes | Heavy | Reserve |
|---|---|---|---|
| quack | up to 4 | 4 | 3G |

## The ROM store

june's NAS holds the ROM sets. Where it is and how to reach it are in
`docs/machines.private.md` (not in git; on quack only). Lanes don't copy
from it. ROMs never go in git.

## quack

- **Accounts:** none recorded
- **Can do:** anything any machine can
- **Cache:** none used (no store); `$GBAA_DATA` is shared by all its lanes
- **Notes:** 24 cores, 30 GB RAM of which ~10 GB is usually available; 7 GB
  swap, often full. Up to four lanes, june's choice (2026-11-18). The
  heavy slot admits four (june, 2026-12-19), so memory decides: an Emerald
  lift build peaks near 7 GB, and two at once usually don't fit. Each
  lane's work tree keeps its own `target/`.

## deck

june's Steam Deck, for play tests only (not a lane: no row in the table).
A lane may use it only after asking june each time and getting a yes. How to
reach it, its accounts and how games get there are in
`docs/machines.private.md` (not in git; on quack only).
