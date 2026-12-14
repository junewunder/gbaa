# gbaa (GBA Advanced)

Static recompiler: GBA ROMs (ARM7TDMI) to Rust, plus a runtime crate.

Visibility: public (github.com/junewunder/gbaa). History before 2026-11-01
is in the private github.com/junewunder/gbaa-private (remote `private`,
branch `private-main` in june's checkout); the public root commit is
those files with private details taken out, not an exact copy. A branch begun before the switch moves over
with `git rebase --onto main private-main <branch>`; a pre-push hook refuses
to push the old history to the public repo.

## Developed in public

Everything tracked is public, and june has OK'd pushing without asking
(the usual ask-first rule for public repos doesn't apply here). So nothing
tracked may hold:

- Game-derived code: translated functions, mod copies, hand ports,
  snapshots of output on a real game. It goes in `mods/<game>/`, which is
  gitignored and its own private repo (lane clones link it in through
  `factory/lane-setup`). Short quotes of a few instructions in a doc are
  fine; whole functions aren't.
- Machine facts: hostnames' tailnet domain, IPs, accounts, the NAS, where
  ROMs come from. They go in `docs/machines.private.md` (gitignored).
- ROMs, saves, or anything taken out of a ROM.

`crates/leak-check` fails `just check` on the private strings it knows
(`$GBAA_DATA/leak-words.txt`, not in git). It only knows what it's told:
when a new private name appears, add it there.

Design lives in `docs/`: `decisions.md` (settled), `references.md`, `ideas.md` (wishes not yet planned). Never commit ROMs or test ROM
binaries; link them from outside the repo.

## Layout and commands

Crates live in `crates/`: `armv4t`, `analysis`, `codegen`, `runtime`
(`#![no_std]`), `desktop`, `native-spike` (the first native port, by
hand), `native-host` (the native programs' front end: headless, or gbaa-desktop's window), `interp` (the headless `gbaa-interp ROM
[--frames N] [--test]` runner), `hole-report` (`gbaa-holes`, what blocks a native
build), and the `disc-check`, `jt-check`, `aw-check` and `mgba-dump` tools; `gbaa-dis` (`just dis`) disassembles ROM code.
C test programs (agbcc and modern GCC builds of each) live in `c/` (`just c-tests`, `c/README.md`).
`codegen`'s `gbaa-lift` is the stage-A lifter (`just lift`, `just
lift-check`; `just lift` ends by running the build and recording where it stops, `just first-stop`); `holes/<game>.toml` are its stand-ins (a commercial game's
are game-derived: `mods/<game>/holes.toml`), `helpers/<game>.toml` its helpers
declared by example (a game's: `mods/<game>/helpers.toml`), `protos/<game>.toml`
its own prototypes over the names files' (a game's: `mods/<game>/protos.toml`). Generated code goes in
`out/<game>/` (gitignored).

- `just check`: fmt, clippy `-D warnings`, tests, `check-nostd`, `rebuildable` and
  `native-check` (needs `just agb-tests`' ROMs in `$GBAA_DATA`). The
  merge gate; the factory's `gbaa check` runs the same steps without just.
- `just check-nostd`: builds `runtime` for `riscv32imac-unknown-none-elf` to
  prove it stays no_std.
- The build lock (`CARGO_BUILD_JOBS=6 scripts/build-lock`, the justfile's
  `lock`: three builds at once) is taken by each recipe around its cargo step. Never
  wrap `just` in it (that deadlocks); a bare `cargo build/test/clippy` takes
  it: `env CARGO_BUILD_JOBS=6 scripts/build-lock cargo …`.
- `just fetch-tests`: shallow-clones the test suites, pinned by commit in
  `scripts/fetch-tests.sh`, into `$GBAA_DATA` (default
  `~/.local/share/gbaa/`): `SingleStepTests-ARM7TDMI/`, `gba-tests/`
  (jsmolka), `armwrestler/` (destoer's GBA build, original and fixed ROMs).
- Everything else (the scored checks `sst`, `sst-ir`, `gba-tests`,
  `armwrestler`, `disc-*`, `jt-score`; agb builds; `gbaa-desktop`; codegen,
  `recompile*` and `first-frame`; sound and `audio-*`; `mgba-diff` and
  `mgba-oracle`): each recipe's justfile comment (`just --list`) and its
  binary's `--help` or module doc are the reference; read them before
  running or changing one. `docs/tools/commands.md` holds the conventions
  they share.
- Comparing across games or programs: `just holes-all`, `just lift-metrics`.

## Factory

The factory is `gbaa`, on wfactory 2. Its code is in `factory2/` (its own
cargo workspace, until wfactory 1's `factory/` leaves). It never runs `just`.

- **Front door:** `cargo run -q --release --manifest-path factory2/Cargo.toml
  -- <args>` (below, `gbaa <args>`). `gbaa up --lanes N --until 07:30`
  starts a run (lanes and a lander, kept up by a user service), `gbaa down`
  stops it, `gbaa status` and `gbaa news` say how it goes, `gbaa tracker …`
  adds, lists and shows units, and owner questions are `gbaa tracker
  question`/`answer`. State lives in `.wf/` at the main checkout's top
  (`gbaa state-dir`); change it only through `gbaa`. Before a night, give
  the machine's `heavy` slot a capacity in `~/.config/wf/machine.toml`, or
  two Emerald lifts can build side by side.
- **Units** (`factory2/src/main.rs`): `change` works one change through a
  session, the gate, a reviewer and the lander; its payload names its
  crates, the pret-score gate's demand on Emerald (`fall` or `hold`) and the
  native routes it keeps (`factory2/src/lib.rs`, `Rule`). `measure` is filed
  each night to run `gbaa pret-score-ci` at main's tip.
- **Checks:** the gate runs fmt, clippy and tests for the unit's crates,
  `gbaa lift-metrics` when codegen changes, Metroid's route (`gbaa
  native-route metroid`), `gbaa pret-gate`, then Emerald's route; the lander
  runs `gbaa check` and `gbaa pret-gate` on the rebased commit. Those
  commands (`factory2/src/commands.rs`, plus `gbaa lift` and `gbaa
  pret-score`) do what the justfile recipes of the same names do, build lock
  and memory cap included; a change to one of those recipes belongs there
  too. Exit 75 means "could not run here" (no ROM, too little RAM): no
  verdict.
- **Sessions** get `factory2/src/rules.md` as ground rules and the session
  tools `lifted_function`, `disassemble`, `view_image`, `run_check` and
  `start_job`. `.mcp.json` serves the same `wf` tools to a session june starts
  in the repo, where `take` works a unit in that session.
- **Spec:** `docs/factory.md`'s Goal and oracle sections hold the readable
  work's rules (Emerald judged against pret's C, Metroid held out). Its
  tracker and loop sections, `factory/`, `factory/factory.just` and the `just
  fleet`/`just status`/`just next` recipes are wfactory 1's, retired and
  kept until #18 removes them; don't use them. Machine facts:
  `docs/machines.md`.
- Talk to the owner in titles, never bare IDs: what a unit is first, the ID after in
  parentheses.
