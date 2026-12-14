# gbaa: the factory

The standing spec for the readable work and the rules any unit meets. The
factory itself is the harness in `harness/` (its README says how it runs);
how a unit is worked is `harness/src/unit.md`, which every unit's session
reads first, and the rules every session in the repo gets are
`harness/src/rules.md`.

## Goal

gbaa recompiles Game Boy Advance ROMs to Rust and runs them on its own
runtime. The goal is **every GBA game**: each ROM recompiles, and the
recompiled build draws and plays what mGBA does at the game's checkpoints,
with almost all guest time in compiled code. june supplies the ROMs (her ROM
folder, `$GBAA_ROMS`, read only); agents never download ROMs.
Settled design: `docs/decisions.md`.

**The far line:** every GBA game recompiles and plays as mGBA does, from
ROMs june supplies. The direction, not the finish.

**Current finish line** (june, 2026-11-28; the `readable` group):
Emerald's native lift reads like pret's C, from general lifter rules.
pret's names, types and prototypes are given; the lift's printing is what's
judged. The goal is not a hand-made Rust Emerald: no Emerald-only rules,
and Emerald stand-ins don't count as progress. The yardstick is
`just pret-score`'s per-function count of machine leftovers against pret's
C (register-named locals, sp arithmetic, raw-address loads and stores,
labelled blocks, matches on code addresses, pointer copies, casts the C
lacks), with no LLM judge for now. Rules are designed looking at Emerald
only; Metroid is held out, scored but never read while designing a rule,
and a rule that helps Emerald but not Metroid is overfitting. Both games'
native route checks keep passing. Done when june passes the gate
`readable/pass`: ten Emerald functions read beside pret's C, half of them
picked at random. The bars for the counts are set with her from the first
measurements (2026-11-29; `just pret-score` prints them, and the group's
CI, `just pret-score-ci`, measures again each night).
**After it:** names and types recovered from the lift alone, for games
with no decomp, scored against pret with its names hidden. It's defined
with june when `readable/pass` passes, not before: this line shows how to
measure readability, and the next one's oracle depends on that.

**Worth the tokens because:** the work is many similar, separately checkable steps (one screen feature,
one test ROM, one game checkpoint), and mGBA judges each without june.

## The unit

**Inputs it may read:** the repo; `$GBAA_DATA` (default
`~/.local/share/gbaa/`: test suites, mGBA's build, source copies, save
states in `states/`); june's ROM folder, read only. Never june's own checkouts.
**What it produces, and where:** code and tests in `crates/`, a
route `units/<name>.toml` per ROM path (its checkpoints, one check;
`crates/route/src/lib.rs`), agb test programs in `agb/<name>/`
(source only; builds go to `$GBAA_DATA/agb/`), docs in `docs/` (plan docs
hold the plan: a unit's measured numbers go in its report, never
in a committed doc; the tool that measured them prints them again, and
`docs/budgets.toml` caps the docs' lines). Outputs go
in `out/units/<name>/`, generated crates in `out/<game>/`.

## The oracle

What decides a unit is right. `just check` (AGENTS.md) is the mechanical
part, the merge gate: the lander runs it (`gbaa check`) on every
commit it lands.

- **Beyond `just check`:** **mGBA is the oracle.** A checkpoint's
  expected hash is what mGBA draws (`just mgba-diff`), never one set by eye;
  `just unit <name>` clears the unit's outputs, then needs mGBA = our
  interpreter = the recompiled build. The scored checks keep their bars and
  run when a unit touches their crate: `sst`, `sst-ir`, `jt-score`,
  `disc-pret` (both builds), `disc-agb` for `armv4t`/`analysis`;
  `first-frame`, `gba-tests`, `armwrestler`, `mgba-oracle` for `runtime`/
  `codegen`. Evidence cites the hashes, counts or pass lines they printed.
- **A check starts from empty outputs** and decides by frame hash,
  registers or counts: stale dumps read as results gave two false passes
  in the trial units.
- **Known noise:** none: runs are deterministic. A difference is a bug or a
  known mismatch, never noise; never rerun to make it go away.
- **Each lane has a work tree of its own** (under `.wf/`), with its own
  `out/`, so another lane's half-done unit can't break its checks.
- **The oracle checks the real target,** not a convenient stand-in. If the
  result ships somewhere (a device, stock software, a printed page), the check
  runs there or against something proven equivalent.

**Independent check:** mechanical where mGBA agrees; independent (a fresh
context compares our frame with the test's `.asm`, a `SCENE.md` or GBATEK)
where mGBA is known wrong, or when a hash is recorded without mGBA.
- *mechanical*: `just check` passing is enough; the worker records the unit done.
- *independent*: a context that didn't do the work checks it. In a session,
  spawn a verifier subagent with a fresh context and wait for it in the
  same call (`run_in_background: false`; give it the unit, its
  acceptance criteria and where the output is; ask for a verdict with
  evidence; a cheaper model is fine for mechanical checks). The harness's
  reviewer reads every unit's change after its gate passes.

**Never make the oracle pass by changing the oracle.** Editing tests, goldens,
baselines, scenarios or pinned dependencies to turn a red check green is a
decision for june (a unit submits `needs` with the question), never a
way to finish a unit.

## What must never be lost

Everything this factory makes is either in git, or rebuilt by a command in
git from inputs that can be fetched again. Lanes' work trees and kept
build folders (`.wf/`) and any editor project are caches of CPU time; losing them costs a rebuild, never
work. If a file vanished and running the scripts wouldn't bring it back
without judgement calls, it belongs in git.

- **Written, so in git:** code, recipes, `units/*.toml`, `agb/<name>/` sources
  and their `SCENE.md`, docs, decisions, known-mismatch lines, committed
  seeds (decision 6).
- **Inputs outside git, never rebuilt:** june's ROM folder (read only)
  and save states in `$GBAA_DATA/states/` (made by playing or by cheats in
  mGBA; each is named in the `units/*.toml` that uses it and worth backing
  up).
- **Derived, so rebuilt:** `out/<game>/` (`just recompile`), `out/units/<name>/`
  (`just unit`), `$GBAA_DATA/agb/` (`just agb-build`, `just agb-tests`),
  test suites (`just fetch-tests`), truth files (`just disc-truth`),
  mGBA's build (`scripts/fetch-mgba.sh`).
- **Hand fixes to derived files** become a pipeline step, and a unit with
  one isn't done until a rebuild reproduces it: fix the generator or its
  input first; else a script step that makes the change; a binary patch
  (xdelta, bsdiff) from the pipeline's output, applied by that step, only
  as a last resort.
- **`just rebuildable`** lists files on disk with no source or copy in git;
  `just check` runs it. It checks that every input a
  `units/*.toml` names exists, and lists untracked files in the repo.
- **The drill:** not used: every unit's check already rebuilds its
  outputs from empty (`just unit` clears `out/units/<name>/` first).

## Done and stopping

- **The factory is done when** june passes the readable gate (ten Emerald
  functions read beside pret's C), the current finish line above. Every ROM
  june supplies is the far line, for after.
- **A unit stops and reports** when it has run about 3 hours (it hands
  back what it learned, to be split or asked about); when a recorded hash
  or bar would change without a stated reason; when the compiled share of
  guest time on a target falls. A unit that needs june submits `needs`; the
  lanes take the next unit meanwhile.
- **June looks** before any change to a settled decision, and before a
  discovery or jump-table bar is lowered.

## Resources

- **Memory:** run anything heavy (builds, checkers, emulators, the pipeline)
  under a cap: a recipe that already uses one, `just capped MEM <cmd>`, or a
  job (`gbaa job start --memory-max MEM --slot heavy -- <cmd>`; a session
  has `start_job`). A runaway
  child must die in its own scope, not take the desktop and every other agent
  down.
  The heavy tools enforce it: `gbaa-lift`, `gbaa-recompile`, `gbaa-holes`,
  `gbaa-lift-check` and `route-check` exit 2 unless they run under a
  memory cap of their own (one shared with the session's shell doesn't
  count; `crates/analysis/src/cap.rs`); `GBAA_UNCAPPED=1` runs one anyway.
  A command killed for going over the cap says "killed: out of memory at
  <cap>": that's the cap, not the pipeline, so record it as such.
- **CPU:** a heavy job takes the machine's `heavy` slot, whose capacity is
  in `~/.config/wf/machine.toml` (`gbaa job room` says who holds it); the
  rest wait their turn.
- **Machines:** which machines run the factory, their lanes, accounts and
  what each can do are in `docs/machines.md`, and only there.
- **Generated and new harness binaries** run under `systemd-run --user
  --scope -q -p MemoryMax=3G -p MemorySwapMax=0` (6G known-heavy), with
  `$$VAR` for systemd-run's own expansion; prove memory is small and flat on
  a tiny input first (`/usr/bin/time -v`). Compiles take the build lock
  (AGENTS.md). Local experiments (a stub, a sabotage run) go in a scratch
  copy and a scratch output folder, never the worktree or the `out/` a
  reviewer reads.
- **GUI:** `--headless` wherever it suffices. A check that needs a real window
  (resize, fullscreen, menus, a pad) runs it in a private headless KWin through
  the `cu` CLI (`cu session`, the linux-computer-use skill), or in a container
  with its own X server; never on june's screen. Anything june must see or
  hear is a gate.
- **Tools on the machines:**
  - Looking at an image: the `view_image` tool, then Read the copy it
    names. Never Read a full-size screenshot or frame dump.
  - Comparing or measuring images: ImageMagick (`magick`, `compare`).
    Pillow isn't installed system-wide: `uv run --no-project --with pillow
    python3 script.py`. A check that stays in the repo goes in Rust
    (`aw-check` and `route-check` read PNGs). Video and audio: `ffmpeg`,
    `sox`. Containers: `podman`.
  - A dependency's source: the cargo registry has two index folders, so a
    `cd` into a glob is refused. Resolve the path first, then use it:
    `d=$(ls -d ~/.cargo/registry/src/index.crates.io-*/sdl3-0.20* | tail -1); grep -n … "$d"/src`.
  - Profiling: `perf` on quack (`perf record -g -- <cmd>`, then `perf
    report --stdio`). It profiles your own processes without root
    (`kernel.perf_event_paranoid` is 2), so no kernel symbols. Run it on a
    release build under `just capped`.
  - `gh issue view N --comments` prints nothing on an issue with no
    comments: read issues with `--json`.
- **Lists every unit adds to clash.** When each unit adds an entry somewhere
  (a registry, an import list, a table), prefer one file per entry, found by
  name (a folder the code scans), over one shared list: two branches adding
  to the same list conflict on merge, two new files never do.
- **Tidy:** something a lane starts and leaves running between units must
  be stopped there, or it runs on after the factory has finished.
- **Long jobs:** anything that may outlast one Bash call is a job: a
  session's `start_job`, or `gbaa job start` by hand (`gbaa job wait` follows
  it). A job over about an hour means the unit is too big: split it per
  checkpoint or per feature.

## wfactory 1's tracker (archived)

wfactory 1 ran this repo until December 2026. Its tracker (units, their
evidence and notes, questions, and the smaller decisions it recorded) is
kept on the branch `tracker-state` of origin, in `tracker/`: `git show
origin/tracker-state:tracker/decisions.json`, or a group's units in
`tracker/groups/<group>.json`. Of its 738 units, 650 were done, 42 dropped
and 14 parked. The readable group's open units moved to the harness's
queue. These were open when it stopped, each to be filed again as a
`change` unit (or dropped) once its card is checked against main:

- gbaa-recompile loses --readable, --mod, --cut, --names (`mod/retire-recompile`)
- Codegen's readable printing is gone (`mod/retire-readable-codegen`)
- Kirby's half-speed mod ported to a lift cut (`mod/half-speed-on-lift`)
- Find what made Kirby netplay feel laggy over fly (`multiplayer/lag-report`)
- Metroid's ROM statics hold no function keys (`native/rom-statics-metroid-keys`)
- Results read by callers in another code context or cut short (`native/lift-returns-cross-context`)
- A guarded write and its opposite write on every path (`native/summary-paired-guards`)
- A direct call passes the flags its callee reads at entry (`native/lift-call-entry-flags`)
- Exact sp: a return through a jumper's pushed lr is proven (`native/lift-frame-exact-jumper-lr`)
- Exact sp: a DMA store by channel index stays in DMA (`native/lift-frame-exact-dma-channel`)
- Exact sp: code run from the stack passes sp on as known (`native/lift-frame-exact-stack-code`)
- Emerald's IRQ stores placed: its System-mode push (`native/lift-for-irq-mode-stack`)
- A constant call through a register passes what it takes (`native/lift-const-call-takes`)
- fn-check compares a hole function's r0-r3 callers read (`native/fn-check-hole-demand`)
- Mirror's pilot stand-ins call keys the lift no longer has (`native/llm-pilot-standins-stale`)
- Rogue's new-game route goes on to an adventure start (`native/rogue-adventure-route`)
- Mirror's fn-check stops at frame 3: CpuSet has no FNS entry (`native/fn-check-mirror-cpuset`)
- Loops to a bound loaded through a pointer print as for (`native/lift-for-bound-through-pointer`)
- fn-check's cut adapter passes a cut's stack parameters (`native/fn-check-cut-stack-params`)
- WarioWare's lift: routine 3's r12 (frame 130) (`native/warioware-stop-routine3-r12`)
- c/macro's diamond macro checks the helper fold (`native/c-macro-diamond`)
- Left mid-way, with branches of the same name on origin: the mod view is
  retired (`unit/mod/retire`); Rogue's lift builds, GenerateFloorLayout's r11
  passed (`unit/native/rogue-build`).
