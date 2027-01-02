# gbaa's harness

gbaa's factory on [wfactory 2](https://github.com/junewunder/wfactory): a
cargo workspace of its own whose binary is `gbaa`. It never runs `just`.

## Running it

Once per machine, from a checkout:

```bash
cargo run --release --manifest-path harness/Cargo.toml -- install
```

That writes `~/.local/bin/gbaa`, a shim that builds and runs the factory
from whichever checkout you stand in (main or a worktree), so it is never
stale. `.mcp.json` (written by `gbaa mcp --install`; commit it when it
changes) serves the factory's `wf` tools to every session started in the
repo, and `gbaa status` says when it is out of date. The same install
generates `harness/mcp.sh`, `harness/hook.sh` and the project hook files for
Claude Code and Codex. Regenerate these together on a wf update. The
hooks remind a resumed session which work it holds, report finished
jobs and failures hidden by a pipe, and warn when tools are missing.
Existing sessions pick up the new server when restarted.

- `gbaa up --lanes N --until 07:30` starts a run: lanes kept up by a user
  service. `gbaa down` stops it.
- Work comes from gbaa's GitHub issues: an open issue labelled `wf-ready`
  is in the queue (see Units). `gbaa status` lists them, with those held
  by an open pull request or waiting on a blocker.
- Sessions run on Claude (`GBAA_FACTORY_MODEL`, default `opus`). `gbaa
  settings set --use-worker codex` moves the open run's sessions to Codex
  (`GBAA_FACTORY_CODEX_MODEL`, default `gpt-6.3-astra`); `gbaa settings
  clear` undoes it. A Codex session doesn't read `auto-mode.json`.
- Codex reviews each attempt's change once, told to stay within the unit.
  Claude judges the fix it asks for, any later one and those made while the
  pull request lands, each in a fresh session. If Codex's plan is held,
  Claude reviews from the start. If Claude's is held while the sessions run
  on Codex, the gate alone judges a fix Codex asked for, unless it holds a
  change to `mods/` that no review has read: that waits for Claude. An attempt gets
  three rounds, and one already in review keeps the order it began with.
- `gbaa status` and `gbaa news` say how it goes. `gbaa tracker …` lists
  and shows the units the factory has claimed; owner questions are `gbaa
  tracker question` and `answer`.
- State is in `.wf/` at the main checkout's top (`gbaa state-dir`). Change it
  only through `gbaa`.
- Before a night, give the machine's `heavy` slot a capacity in
  `~/.config/wf/machine.toml`, or two Emerald lifts can build side by side.

In T3 Code, gbaa's project has a `wf-overseer` MCP server: wfactory's
shared overseer bridge, pointed at this checkout and
`harness/target/release/gbaa`. In any thread, ask in plain words to start
and oversee the factory, how it goes, to stop it, or to take over an
existing run. That thread becomes the overseer: the bridge hands it
wfactory's guide and `docs/overseeing-a-run.md`, and it wakes by running
the bridge's wait command in the background. A takeover never starts a
run. A new run is one lane for 8h unless you say otherwise. What the
overseer may do here without asking is in `docs/overseeing-a-run.md`.

For one night, from the main checkout, check `gbaa status` and `gbaa job
room`, and read the first `wf-ready` issue it lists.
`gbaa up --lanes 1 --until 8h --dry-run` checks the build transition only.
Remove `--dry-run` to start. The stop time ends claims, with 20 minutes
of grace by default. In the morning, read `gbaa news` and the unit's
report alongside the changes to the lift. A lower score alone cannot
pass the owner's reading gate in `docs/factory.md`.

## Units

`src/main.rs` defines two kinds:

- **`change`** is one GitHub issue labelled `wf-ready`, worked through a
  session, the gate, a reviewer and a pull request. Claiming it opens a
  draft pull request that closes the issue, so a second machine sees it
  taken. The issue's body is the card; its `## Gate` section holds a
  ```toml block, the `Rule` in `src/lib.rs`: the crates it changes, the
  pret-score gate's demand on Emerald (`[pret_gate]`, `need = "fall"` or
  `"hold"`, which `kinds`, and what to `accept`) and the native `routes` it keeps. An issue
  without one is answered with a question. A blocked-by link to another
  issue holds it until that one is closed as completed. Before working on
  saved commits, a lane rebases them onto the latest remote main. A
  conflict goes to the session for resolution.
- **`measure`** is filed each night in wf's own queue to run `gbaa
  pret-score-ci` and `gbaa compare-lift` at main's tip, so the
  playthrough score is recorded beside pret-score. A lane takes it before
  any issue.

A card looks like this:

````markdown
What to change, an Emerald example beside pret's C, a case to leave alone.

## Gate

```toml
crates = ["codegen"]
routes = ["metroid", "emerald"]

[pret_gate]
need = "fall"
kinds = ["goto"]
```
````

With `kinds` given, pret-gate also fails when another Emerald kind rises by
more than 100, or `wrong_types` or `untyped_ptrs` by more than 5. A card
accepts such a rise by naming the kind and the reason, which the gate's row
records:

```toml
[pret_gate.accept]
casts = "pret casts here too"
```

## Checks

The gate runs fmt, clippy and tests for the unit's crates, `leak-check`
(no private string in a tracked file or commit message), `gbaa
lift-metrics` when codegen changes, Metroid's route (`gbaa native-route
metroid`), `gbaa pret-gate`, the playthrough cases (`gbaa compare-lift`),
then Emerald's route. After the gate and review pass the factory posts
the `gbaa/factory` commit status on that head and opens the pull request.
The landing checks, `gbaa check`, `gbaa pret-gate` and `gbaa
compare-lift`, run only on a repair pushed after the pull request has
opened, never on its first head. A check every change must pass belongs
in the gate too. The factory merges each pull request as one commit: a
branch whose later commit mends a conflict can't be rebased by GitHub.
Only trusted labels admit work. Issue text and comments are checked for
push access, including the last editor. An untrusted body stops the attempt
and untrusted comments are omitted.

`gbaa compare-lift` lifts Emerald and plays every case in
`crates/play/cases/emerald` on the lift and on the ROM (see
`docs/mod-benchmark.md`). It fails if a passing case breaks or a known
failure changes, better or worse. With `--replay out/lift-NEW` it also plays
the new lifter's build and compares all of RAM. The unit's `crates` decide whether it
runs, so a card says nothing about it:

- `analysis`, `codegen` or `runtime`: always.
- `play`: only if a file under `crates/play/cases` differs from the
  merge-base with origin/main. The factory looks when the session has ended,
  and again after a repair, before it asks for the `heavy` slot. With no
  case changed the gate runs `gbaa cases-unchanged` instead, which takes no
  slot. It fails if the head it judges has a changed case after all, such as
  one that came in with another commit on the pull request's branch. The
  next round's gate then plays the cases.
- any other crate: not at all.

Emerald's route stays beside it: the route compares sound and the way
from reset to the truck, the cases the pictures of later play.

A readability rule targets one construct. Pick the corresponding kind
for `fall` and name an Emerald example and a case to leave alone. The
gate sums multiple kinds, so one can hide a regression in another.
`fall` also requires at least as many Emerald functions matched to C.
Metroid's totals are for review only. A runtime fix uses `hold` and a
test that exposes the fault independently of the score.

Those commands, with `gbaa lift` and `gbaa pret-score`, are the factory's
own (`src/commands.rs`). Each but `compare-lift` and `replay`, which have no recipe,
does what the justfile recipe of the same name does, and keeps what the
recipe guaranteed:

- Every compile takes the build lock (`scripts/build-lock`,
  CARGO_BUILD_JOBS=6).
- A heavy tool runs in a memory-capped systemd scope of its own. The scope
  is skipped when FACTORY_CAPPED_IN is set, because the caller's scope caps
  it, and off Linux.
- Exit 75 means "could not run here" (no ROM or save, too little RAM): no verdict.

A change to one of those recipes belongs in `src/commands.rs` too.

The factory puts its own binary's folder first on the PATH it gives
checks, jobs and sessions, so `gbaa` there is the build the run started
from, not the work tree's. A unit that changes `src/commands.rs` is
therefore checked with main's version of those commands, until it lands
and the run moves onto a new build.

## A unit's half in the mods repo

`mods/` is a private repo of its own. Each unit gets its own work tree of
it at `mods` in its lane, on a local branch named as the unit's public one
and started from the mods repo's `main` (`src/mods.rs`). Lanes don't see
each other's edits, nor uncommitted ones in the main checkout, and a
sandboxed session can write there because it lies inside the lane's tree.
A tree on no branch, such as the nightly measure's, still links to the main
checkout's `mods`.

After each session the harness commits what changed in `mods/`. When the
session is done it makes that one commit on the mods repo's current
`main`. If the unit changed nothing there, nothing below applies.

1. The checks run with the mods tree's hash in their command, since wf
   reuses a pass by the public tree alone. A pass from the session's own
   `run_check` is not reused.
2. The reviewer reads the private diff from `.wf-gathered/mods.diff`.
3. Before the pull request opens, the half is rebased again and a push is
   tried with `--dry-run`. A conflict goes back to the session, with the
   markers in the files, and the public half waits.
4. Once the pull request has merged, the half is rebased and pushed to
   the mods repo's `main`. A clean main checkout on `main` follows it. One
   with uncommitted work is left as it is, and the lane's log says so.

A unit that changed only `mods/` opens no pull request for merging: the
harness pushes the half, closes the issue and finishes the unit.

The two pushes can't be one step. If `main` of the mods repo moves into a
conflict between them, or stops answering, the unit ends with a question
saying that its mods half did not land. `gbaa land-mods` lists such
halves and `gbaa land-mods BRANCH` tries one again. The question says how
to resolve a conflict.

A session's report becomes a public commit message. One that repeats five
words in a row of the private diff or a whole short line of it, or names a
changed private file that the public repo doesn't, is sent back, and the
commit made from it is taken back before anything is pushed. That compares
words, so it can't catch a paraphrase or a lone name from the diff, and it doesn't read the public half's files: the
reviewer is asked to.

## Reusing generated crates

`gbaa lift`, `gbaa native-route`, `gbaa compare-lift`, `gbaa replay`, `gbaa pret-gate` and
`gbaa pret-score-ci` share a lift when their inputs match. The scorer asks the harness for
each lift after building its own checkout's tools. Standalone `just`
commands still run those tools directly. The gate also keeps its summaries
by commit under `$GBAA_DATA/pret-score-cache`. It checks the external ROMs,
holes files, maps, character tables and C sources before reusing one.

wf stores successful generations under `$(gbaa state-dir)/builds/entries`.
One writer owns each key. Other callers wait and receive independent
copies. A session can edit its copy in `out/` without affecting the next
check. Keep this cache private, since a generated crate includes the ROM.
The factory prunes entries unused for 24 hours. Inspect them with
`gbaa cache list` and compare keys with `gbaa cache why gbaa-lift`.

The lift key includes the generator binary, ROM, flags and their input
files (holes, helpers, prototypes and bars), generated-helper thresholds,
both layers of names maps, external character tables and analysis switches.
A different checkout path also changes the key because generated Cargo
manifests refer to the checkout's runtime crates by absolute path.
Custom modes such as cutting a mod or supplying an extra names directory
run directly. The route's play crate has a separate key for its recompiler,
ROM and native timing flags.

An edit to the printer changes the lift key. To keep that edit cheap,
the tools also ask wf for discovery, patch observations, function flow,
heap analysis and the play build's observed overlays and block variants
separately. Each pass hashes its actual inputs and
the version of the analysis compiled into the generator. Discovery is
shared with the play generator, the route checker and the new lifter
(`gbaa-read`) when their roots match.
`gbaa-read` keeps more there, from any work tree and run by hand too
(`just read --help`): printed games, whole outputs, and verdicts function
by function. wf's own `kept_results` does that, through
`crates/lifter/src/kept.rs`.
The private `--pass-cache` helper holds the wf claim while the caller
computes a miss. A truncated result is discarded. A tool run by itself
or without a working helper computes the pass locally.

The harness restores only changed files, leaving Cargo's build inputs
untouched when identical. Cargo keeps the built programs in
`target/recompiled` and checks dependencies, flags and the compiler on
each run. The first-stop and route checks still run. With enough memory
the play build starts alongside the lift. Set `GBAA_LIFT_TIMINGS=1` for
stage times. A trace such as `GBAA_HEAP_TRACE=1` bypasses the whole
crate and the traced pass so the trace is produced again. For score commands, each game's generator log is beside
its output folder, for example `out/lift-emerald.log`.

## Play and investigate

`gbaa play games` lists configured games and starts. The session tool
`play` takes the same arguments as a JSON array, one string per argument.
For example, pass `{"args":["go","walk","--keys","down:40"]}` after starting
the playthrough. Pass an empty array for help.

The checkout supplies the interpreter. ROMs come from `$GBAA_ROMS` and
saves and source maps from `$GBAA_DATA`. See [games.toml](../crates/play/games.toml).
Reset and scripted starts work without saved progress. Named fields and function tracing need
a matching map. Metroid stays held out.

To find code that runs when moving, play two branches from the same point.

```bash
gbaa play start walk emerald rustboro
gbaa play go walk --keys wait:40
gbaa play go walk --from 0 --keys down:40 --writes 'gSaveBlock1Ptr->pos.y'
gbaa play code walk --step 2 --not 1
gbaa play ask walk --step 2 --calls PlayerStep --look 3
```

Each step keeps its inputs, state and pictures under ignored `out/play/NAME/`.
Use a new name for a new run. `ask` replays a step without advancing it.
`compare` replays a branch against mGBA. It checks every hash, allows
eight frames of drift, then samples up to 200 unmatched frames for a
pixel comparison with one level of tolerance per color channel. It
reports unresolved frames. This is a diagnostic, not a route gate.
`route` prints draft TOML for reset-based runs. Review every difference
before using it. Keep game output and private paths out of git.

## Audio

`gbaa audio-check ROM [FRAMES]` builds the exact-timing recompiler and
compares its FIFO output, hashes, drops and sample counts with the
interpreter. `gbaa mgba-audio-diff ROM FRAMES [STATE]` compares FIFO
and PSG dumps byte for byte. A shared mGBA state avoids boot drift.
A mismatch reports the first record and nearby swaps or a window of
stereo samples. The just recipes call these same commands.

`gbaa audio-suite` runs the square, wave/noise and Direct Sound programs
from `just agb-tests` against mGBA after the first VBlank. Select one with
`gbaa audio-suite psg-square`. Direct Sound uses a 1024-cycle period, so
its frame counts alternate. Use the suite for it. The separate
`audio-check` requires a whole number of samples per frame.

## Sessions

In a checkout, wf scopes fmt, clippy and tests to changes under `crates/`
and the root Cargo files. Changes under `harness/` select `harness-tests`
for its separate workspace. Runtime sound, desktop capture and harness
audio changes also select `audio-suite`. Changes to `analysis`, `codegen`,
`runtime` or the playthrough cases select `compare-lift`.

Every session gets `src/rules.md` as ground rules, and the lookups
`lifted_function`, `lift_grep`, `rust_item`, `lift_bars`, `names`,
`disassemble` and `view_image`, which read the checkout or work tree it
works in. They came from mining the sessions' tool calls (`report tools`
does this from the factory's own log): each replaces a grep, `sed -n` range
or awk script many sessions wrote by hand. A unit's session also reads `src/unit.md` (how a unit is
worked), its card and the games, and gets `run_check` and `start_job` for
the unit's checks, the lifts and `compare-lift`.

A session june starts in the repo works in june's own checkout. Its `start_job`
runs the heavy commands as jobs that wait for memory beside the lanes'
(`operator_jobs` in `src/lib.rs`: both lifts, `compare-lift`, `check`, both routes, `replay`,
`pret-gate` with Emerald holding, `pret-score`), and `take` works a unit from
that session in the unit's own work tree under `.wf/`, as a lane would, under
the same gate and landing as a lane's; june's checkout keeps its branch and
files, and the take is refused while it is on the unit's branch.
