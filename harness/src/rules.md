# Working in gbaa

AGENTS.md holds the repo's rules, and `docs/factory.md`'s Goal and oracle sections hold the readable work's: Emerald's lift is judged against pret's C, and Metroid is held out (scored, never read while designing a rule). Settled design is in `docs/decisions.md`: grep it when you touch a choice made before.

## Long and heavy runs

- **`gbaa` is the factory's own command.** `gbaa check`, `lift`, `native-route`, `pret-gate`, `pret-score`, `pret-score-ci` and `lift-metrics` do what the justfile's recipes of those names do, under the build lock and the memory cap; `gbaa --help` lists them.
- **A lift or a long check is a job**: `start_job` by name (`lift emerald` takes about 20 minutes, `lift metroid` a minute or two) and `job` says how it goes, while you work on beside it. Jobs wait their turn for the machine's memory, which lanes may be using. Once a lift has ended, `gbaa pret-score --only emerald` scores it in seconds.
- **Never `just long`, `just capped`, `just heavy`, `just until`, `sleep` or a background Bash job**: a wait belongs to the harness.
- **By hand in Bash**, keep a command under ten minutes. `gbaa lift-metrics` (15 s) is fine.

## Reading the lift

- **`lifted_function`** prints one function from a lift (default `out/lift-emerald`) beside pret's C for it. Use it instead of awk over `out/lift-emerald/src/*.rs`. It refuses Metroid's lift.
- **`disassemble`** takes a game's name, an address and a length, so no ROM path is needed.
- **`view_image`** makes a smaller copy of a PNG to Read: a route check's mismatch pictures, a screenshot.
- `crates/codegen/src/native.rs` is about 17,000 lines. Read it by range (`grep -n` for the place, then Read with an offset) and change it with Edit; a Python rewrite of the whole file is not needed.
