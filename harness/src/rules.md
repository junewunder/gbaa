# Working in gbaa

AGENTS.md holds the repo's rules, and `docs/factory.md`'s Goal and oracle sections hold the readable work's: Emerald's lift is judged against pret's C, and Metroid is held out (scored, never read while designing a rule). Settled design is in `docs/decisions.md`: grep it when you touch a choice made before. `memory/MEMORY.md` indexes facts that cost earlier sessions real time to find: read the ones your work touches.

## Long and heavy runs

- **`gbaa` is the factory's own command.** `gbaa check`, `lift`, `native-route`, `pret-gate`, `pret-score`, `pret-score-ci` and `lift-metrics` do what the justfile's recipes of those names do, under the build lock and the memory cap; `gbaa --help` lists them.
- **A lift is a job**: `start_job` by name (`lift emerald` takes about 20 minutes, `lift metroid` a minute or two) and `job` says how it goes, while you work on beside it. A session june started can start `check`, the routes, `pret-gate` and `pret-score` that way too. Jobs wait their turn for the machine's memory, which lanes may be using. Once a lift has ended, `gbaa pret-score --only emerald` scores it in seconds.
- **Never `just capped`, `gbaa job start`, `sleep` or a background Bash job**: your session is under one memory cap already, and a wait belongs to the harness.
- **By hand in Bash**, keep a command under ten minutes. `gbaa lift-metrics` (15 s) is fine.
- **The machine's memory is the harness's to share out.** Start heavy work as a job rather than sizing the machine up with `free`, `ps` or `journalctl`, and never kill a process you didn't start in this session: a job that waits for room starts when there is some.
- **Stay in your own tree.** Your scratch goes in its `out/`; don't `cd` into another checkout or work tree, or read their lifts.

## Reading a lift

- **`lifted_function`** prints one function from a lift (default `out/lift-emerald`) beside pret's C for it. Use it instead of awk over `out/lift-emerald/src/*.rs`. It refuses Metroid's lift.
- **`disassemble`** takes a game's name, an address and a length, so no ROM path is needed.
- **`lift_grep`** finds the lines of a lift that hold an address, constant or name.
- **`names`** looks a name or address up in a names map (default pokeemerald's).
- **`view_image`** makes a smaller copy of a PNG to Read: a route check's mismatch pictures, a screenshot.

## Reading and changing the code

- **`rust_item`** prints a fn, type or const under `crates/` by name, with its file and line range: use it before `grep -n` and `sed -n` ranges. `crates/codegen/src/native.rs` is about 17,000 lines; Read it by range.
- **`lift_bars`** prints one program's settings and bars from `crates/codegen/lift-check.toml`.
- **Change files with Edit**, any file: a Python or `sed -i` rewrite is not needed.
