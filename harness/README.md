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

- `gbaa up --lanes N --until 07:30` starts a run: lanes and a lander, kept
  up by a user service. `gbaa down` stops it.
- `gbaa status` and `gbaa news` say how it goes. `gbaa tracker …` adds,
  lists and shows units; owner questions are `gbaa tracker question` and
  `answer`.
- State is in `.wf/` at the main checkout's top (`gbaa state-dir`). Change it
  only through `gbaa`.
- Before a night, give the machine's `heavy` slot a capacity in
  `~/.config/wf/machine.toml`, or two Emerald lifts can build side by side.

In T3 Code, gbaa's project has a `wf-overseer` MCP server: wfactory's
shared overseer bridge, pointed at this checkout and
`harness/target/release/gbaa`. In any thread, ask in plain words to start
and oversee the factory, how it goes, to pass something on to the
overseer, to stop it, or to take over an existing run. A takeover attaches
to the open run and its watch with the budget and history they have. It
never starts a run. A new run is one lane for 8h unless you say otherwise.
The watch acts only within what its start grants. For gbaa, a start grants
`max_lanes: 4`: june lets the overseer move lane counts up to quack's cap
(`docs/machines.md`). Requeues (`requeue`) and answers to questions
(`answers`) are granted only when she names them. `resize` refuses a run
started with `--kind`.

For one night, from the main checkout, check `gbaa status`, `gbaa job room`
and `gbaa tracker list`. Inspect the first card with `gbaa tracker show ID`.
`gbaa up --lanes 1 --until 8h --dry-run` checks the build transition only.
Remove `--dry-run` to start. The stop time ends claims, with 20 minutes
of grace by default. In the morning, read `gbaa news` and the unit's
report alongside the changes to the lift. A lower score alone cannot
pass the owner's reading gate in `docs/factory.md`.

## Units

`src/main.rs` defines two kinds:

- **`change`** works one change through a session, the gate, a reviewer and
  the lander. Its payload (`Rule` in `src/lib.rs`) names its crates, the
  pret-score gate's demand on Emerald (`fall` or `hold`, and which kinds)
  and the native routes it keeps. Before working on saved commits, a lane
  rebases them onto the latest remote main. A conflict goes to the session
  for resolution. The harness leaves an owner's checkout alone on `take`.
- **`measure`** is filed each night to run `gbaa pret-score-ci` at main's
  tip.

## Checks

The gate runs fmt, clippy and tests for the unit's crates, `gbaa
lift-metrics` when codegen changes, Metroid's route (`gbaa native-route
metroid`), `gbaa pret-gate`, then Emerald's route. The lander runs `gbaa
check` and `gbaa pret-gate` on the rebased commit.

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
`pret-gate` with Emerald holding, `pret-score`), and `take` works a unit in
that session, under the same gate and landing as a lane's.
