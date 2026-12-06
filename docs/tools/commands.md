# Commands: the conventions

What the recipes and tools share that no single one of them says. Each
recipe's reference is its comment in the justfile (`just --list`) and
its binary's `--help` or module doc; read those before running or
changing one.

## Caps and heavy runs

`gbaa-lift`, `gbaa-recompile`, `gbaa-holes`, `gbaa-lift-check` and
`route-check` (but `--args` and `--missing`) refuse to run unless under a
memory cap of their own (`analysis::cap`). The recipes give them one
(the justfile's `cap`); by hand, run one through `just capped`, `just
long start` or that systemd-run line. `GBAA_UNCAPPED=1` skips the check,
for a small input you've measured. A recipe whose comment says "Heavy"
builds a generated crate, which `build-recompiled` refuses below its RAM
need.

## Timing

Every check that runs `gbaa-desktop`, a recompiled build or a recompile
passes `--timing exact` (mGBA's model; `route-check --args` prints it),
and so must a new one, or it compares an instant run with mGBA. A game's
build and a `--cut` default to instant; `gbaa-interp` is exact unless told.

## Before and after a change

Compare the corpus with `just holes-all`, not a loop over `just holes`:
run it on main, then on the branch with `--against` the first run's DIR
(`--from DIR` renders a run already made at the commit wanted).

## Routes

- A new checkpoint's `hash` is mGBA's, never one set by eye:
  `target/release/mgba-dump ROM --frames N --input S --frame-hashes F`
  writes every frame's, with S as the route's runs pass it. A comment
  beside each hash says how it was verified.
- `target/release/route-check --args units/NAME.toml` prints the arguments
  every runner gets, one a line, so another build can run along the route
  (v1 against structured: `mapfile -t a < <(route-check --args …); BIN
  "${a[@]}" --headless`). `route-check --timing T …` runs our builds and
  the recompile at T instead.
- `just unit` exits 1 on a FAIL, 2 on a bad route file, and 75 when this
  machine couldn't run it (a build refused or broke, often for free RAM):
  not a verdict.

## Lift mods

A re-cut (`gbaa-lift … --cut DIR` with no KEY) merges the edits with
`git merge-file`, which ignores no whitespace: a function edited in a cut
made before the lift printed each statement at its block's depth
(native/lift-indent) conflicts on every line that moved. Settle it keeping
the edit's side, as `git merge-file --ours` would, and re-indent that, or
put `orig/`'s text back in `src/`, re-cut, and make the edit again. A
game's mod goes in `mods/<game>/<mod>/`.

## Saves and settings

Work on copies of saves. The cable club saves the game, so the link and
trade checks run on copies of `alice.sav` and `bob.sav`; a save loaded
with `mgba-dump --save FILE` is a copy, never the owner's own file. Lanes
set `GBAA_CONFIG_DIR` (or pass `--pad-config`) so the remap screen never
writes the owner's mapping file.
