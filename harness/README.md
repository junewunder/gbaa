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
repo, and `gbaa status` says when it is out of date.

- `gbaa up --lanes N --until 07:30` starts a run: lanes kept up by a user
  service. `gbaa down` stops it.
- Work comes from gbaa's GitHub issues: an open issue labelled `wf-ready`
  is in the queue (see Units). `gbaa status` lists them, with those held
  by an open pull request or waiting on a blocker.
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
  `"hold"`, and which `kinds`) and the native `routes` it keeps. An issue
  without one is answered with a question. A blocked-by link to another
  issue holds it until that one is closed as completed. Before working on
  saved commits, a lane rebases them onto the latest remote main. A
  conflict goes to the session for resolution.
- **`measure`** is filed each night in wf's own queue to run `gbaa
  pret-score-ci` at main's tip. A lane takes it before any issue.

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

## Checks

The gate runs fmt, clippy and tests for the unit's crates, `gbaa
lift-metrics` when codegen changes, Metroid's route (`gbaa native-route
metroid`), `gbaa pret-gate`, then Emerald's route. The pull request's
gate runs `gbaa check` and `gbaa pret-gate` on every head the factory
pushes, and the factory merges it (rebase) once they pass.

A readability rule targets one construct. Pick the corresponding kind
for `fall` and name an Emerald example and a case to leave alone. The
gate sums multiple kinds, so one can hide a regression in another.
`fall` also requires at least as many Emerald functions matched to C.
Metroid's totals are for review only. A runtime fix uses `hold` and a
test that exposes the fault independently of the score.

Those commands, with `gbaa lift` and `gbaa pret-score`, are the factory's
own (`src/commands.rs`). Each does what the justfile recipe of the same
name does, and keeps what the recipe guaranteed:

- Every compile takes the build lock (`scripts/build-lock`,
  CARGO_BUILD_JOBS=6).
- A heavy tool runs in a memory-capped systemd scope of its own. The scope
  is skipped when FACTORY_CAPPED_IN is set, because the caller's scope caps
  it, and off Linux.
- Exit 75 means "could not run here" (no ROM, too little RAM): no verdict.

A change to one of those recipes belongs in `src/commands.rs` too.

The factory puts its own binary's folder first on the PATH it gives
checks, jobs and sessions, so `gbaa` there is the build the run started
from, not the work tree's. A unit that changes `src/commands.rs` is
therefore checked with main's version of those commands, until it lands
and the run moves onto a new build.

## Sessions

Every session gets `src/rules.md` as ground rules, and the lookups
`lifted_function`, `lift_grep`, `rust_item`, `lift_bars`, `names`,
`disassemble` and `view_image`, which read the checkout or work tree it
works in. They came from mining the sessions' tool calls (`report tools`
does this from the factory's own log): each replaces a grep, `sed -n` range
or awk script many sessions wrote by hand. A unit's session also reads `src/unit.md` (how a unit is
worked), its card and the games, and gets `run_check` and `start_job` for
the unit's checks and lifts.

A session june starts in the repo works in june's own checkout. Its `start_job`
runs the heavy commands as jobs that wait for memory beside the lanes'
(`owner_jobs` in `src/lib.rs`: both lifts, `check`, both routes,
`pret-gate` with Emerald holding, `pret-score`), and `take` works a unit from
that session in the unit's own work tree under `.wf/`, as a lane would, under
the same gate and landing as a lane's; june's checkout keeps its branch and
files, and the take is refused while it is on the unit's branch.
