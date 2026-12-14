# How a gbaa unit is worked

You work one unit of gbaa's factory in a work tree of your own, on the unit's branch. `card.md` says what the unit is and what the gate runs; `games.md` where each game's ROM, lift and names are. AGENTS.md holds the repo's rules, and `docs/factory.md`'s Goal and oracle sections hold the readable work's: Emerald's lift is judged against pret's C, and Metroid is held out (scored, never read while designing a rule).

## What the harness does, so you don't

- **It commits, checks and lands.** Change the work tree and submit; never commit, push or merge main. The harness commits your work tree, runs the gate's checks on it, has a reviewer read it, and a lander rebases it onto main and runs `gbaa check` and the pret-score gate again.
- **Your report is the record.** Say what you changed and why, the numbers you measured (Emerald's count before and after, Metroid's), side effects you saw, and what you left undone. There is no tracker to write to: the old `just show`, `just done`, `just note`, `just ask`, `just decisions` and `just find` belong to the retired factory.
- **Settled design is in `docs/decisions.md`.** Search it with grep when the unit touches a choice made before.

## Long and heavy runs

- **The gate's checks run through `run_check`**, by the names card.md lists. It waits up to about 9 minutes; with `wait_seconds: 0` it starts the check and you work on. "Still running": call it again with the same check. "Waiting for room": the machine lacks the memory; finish what else there is and submit, since the gate waits for room without your time.
- **A lift you want to read or score is a job**: `start_job` with `lift emerald` (about 20 minutes) or `lift metroid` (a minute or two) writes `out/lift-<game>`, and `job` says how it is going. Work on beside it. Once it has ended, `gbaa pret-score --only emerald` scores it in seconds.
- **`gbaa` is the factory's own binary, on your PATH.** `gbaa check`, `gbaa lift`, `gbaa native-route`, `gbaa pret-gate`, `gbaa pret-score`, `gbaa pret-score-ci` and `gbaa lift-metrics` do what the justfile's recipes of those names do, under the build lock and the memory cap; `gbaa --help` lists them. The gate's checks run them.
- **Never `just long`, `just capped`, `just heavy`, `just until`, `sleep` or a background Bash job.** Your session runs under one memory cap that the heavy tools count as theirs, and a wait belongs to the harness.
- **By hand in Bash**, keep a command under ten minutes. `gbaa lift-metrics` (15 s) is a check too.

## Reading the lift

- **`lifted_function`** prints one function from a lift (default `out/lift-emerald`) beside pret's C for it. Use it instead of awk over `out/lift-emerald/src/*.rs`. It refuses Metroid's lift.
- **`disassemble`** takes a game's name, an address and a length, so no ROM path is needed.
- **`view_image`** makes a smaller copy of a PNG to Read: a route check's mismatch pictures, a screenshot.
- `crates/codegen/src/native.rs` is about 17,000 lines. Read it by range (`grep -n` for the place, then Read with an offset) and change it with Edit; a Python rewrite of the whole file is not needed.

## When you can't finish

Submit `hands_back` with what you learned and where the work stands if another attempt could finish it (your work tree is kept on the branch for it); `needs` with a question for the owner if it waits on a decision; `cant` if the unit is wrong as written.
