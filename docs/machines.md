# Machines

The only place facts about this factory's machines live: which machines run
it, how many lanes each runs, the account each app runs under, and what each
machine can do. Every other doc points here instead of restating them. The
overseer reads this file at the start; each loop session gets its own
machine's section (`## <machine>`) in its prompt. When the owner says
anything about a machine or an account, it goes in here and is committed
before anything else happens.

`init.sh` wrote the table from the owner's profile (`scripts/profile.sh
machines` in the skill). One machine with one lane is the normal case; more
machines are opt-in (the skill's docs/scaling-out.md).

## Lanes

The scripts read this table (`factory/machines.sh`); keep its columns.

| Machine | ssh | Lanes | Takes | Checkout | Can | Cache | Heavy | Reserve | GPU |
|---|---|---|---|---|---|---|---|---|---|
| quack | quack | 4 | any | ~/Documents/homelab/gbaa | — | 100G | 6 | 3G | 0 |

The columns' meanings are in the wfactory skill's template
(`template/docs/machines.md`). More rows (machines whose details stay out of
git) live in the same table in `docs/machines.private.md`; the scripts read
both, and a private row wins over a public one for the same machine.

## The ROM store

june's NAS holds the ROM sets. Where it is and how to reach it are in
`docs/machines.private.md` (not in git; on quack only). Lanes don't copy
from it. ROMs never go in git.

## quack

- **Accounts:** none recorded
- **Can do:** anything any machine can
- **Cache:** none used (no store); `$GBAA_DATA` is shared by all its lanes
- **Notes:** 24 cores, 30 GB RAM of which ~10 GB is usually available; 7 GB
  swap, often full. Four lanes, june's choice (2026-11-18). Heavy 6
  (2026-11-13: six sweep workers left load at 6 of 24 threads with 4): 24
  threads, and the memory budget gates each job. Each lane clone has its
  own `target/`.

## deck

june's Steam Deck, for play tests only (not a lane: no row in the table).
A lane may use it only after asking june each time and getting a yes. How to
reach it, its accounts and how games get there are in
`docs/machines.private.md` (not in git; on quack only).
