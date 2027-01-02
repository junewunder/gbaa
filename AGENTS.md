# gbaa (GBA Advanced)

Static recompiler: GBA ROMs (ARM7TDMI) to Rust, plus a runtime crate.

Visibility: public (github.com/junewunder/gbaa). History before 2026-11-01
is in the private github.com/junewunder/gbaa-private (remote `private`,
branch `private-main` in june's checkout). A branch begun before the switch moves over
with `git rebase --onto main private-main <branch>`; a pre-push hook refuses
to push the old history to the public repo.

## Developed in public

Everything tracked is public, so nothing tracked may hold:

- Game-derived code: translated functions, mod copies, hand ports,
  snapshots of output on a real game. It goes in `mods/<game>/`, which is
  gitignored and its own private repo (each unit gets a work tree of it:
  `harness/README.md`). Short quotes of a few instructions in a doc are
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
(`#![no_std]`), `desktop`, `native-host` (the native programs' front end), `interp` (headless), `hole-report` (`gbaa-holes`), `lifter` (`just read`, `just lift`), `guest` and `console` (what a printed game is written on, and the machine under it), and the `disc-check`, `jt-check`, `aw-check` and `mgba-dump` tools; `gbaa-dis` (`just dis`) disassembles ROM code.
C test programs (agbcc and modern GCC builds of each) live in `c/` (`just c-tests`, `c/README.md`).
`just lift` makes a game a program (`gbaa-read crate`) from the names files and
`mods/<game>/`'s `facts/` and `hand.rs`, builds and runs it, and records where it stops (`just first-stop`).
`codegen`'s `gbaa-lift` is the old lifter, still behind `just lift-check`, `lift-find`, `fn-check` and the mods (#185); `holes/<game>.toml` are its stand-ins (a commercial game's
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

## One product, no leftovers

What replaces something deletes it in the same change, or names the open
issue that will. No copy "for now", no shim: the tag
`before-new-lifter-2026-12-31` keeps the past. `crates/codegen/src/native`
is being replaced (decisions.md, 17): fix bugs there, never improve it.

## Factory

- The factory is `gbaa`, on wfactory 2; its code is `harness/`, and
  `harness/README.md` says how it runs and installs. Front door: `gbaa
  <args>` (`up`, `down`, `status`, `tracker`, …). It never runs `just`: its
  checks are its own commands (`gbaa check`, `gbaa lift`, …), and a change
  to a recipe they mirror belongs in `harness/src/commands.rs` too.
- Overseeing from T3 (`wf-overseer` tools): `harness/README.md` says
  how it works; `docs/overseeing-a-run.md` is what the overseer may do.
- `docs/factory.md`'s Goal and oracle hold the readable work's rules.
  Machines: `docs/machines.md`. Facts that cost real time to
  find go in `memory/` (`gbaa memory` rebuilds its index).
- Push to `main` and merge pull requests that pass on it without asking
  june. Never force-push.
- Talk to the owner in titles; IDs only after, in parentheses.
