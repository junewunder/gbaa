---
title: Rewriting a function's IR before the lift's analyses see it
hook: a fold that reads a block's entry register makes the summaries refuse its caller's prototype; check a game's metrics diff, not only its route
---

The diamond fold (native/lift-task-struct, 2026-12-07, `codegen::native::fold`) rewrites `built`'s
functions before `code()`, so every analysis (summaries, frames, types) sees the folded blocks. What
cost an hour to see:

- A `Select` reading a register's old value where one arm left it reads the block's *entry* value on
  both paths. Where the head block starts after a call, that is the callee's clobbered r2/r3: the
  summaries took it as a proven read of a result the callee doesn't return and refused TaskCreate's
  prototype everywhere (`r0 = TaskCreate(g, …)` became `(r0, r2, r3) = x_08152b01(g, Regs {…})`). The
  native route still passed: only the output's shape showed it. The fold now drops a write the join
  block kills first and refuses one whose old value the head never wrote.
- So for an IR rewrite, diff `metrics.toml` against a lift of the base (`lines`, `reg_webs_typed`,
  signatures) and read a few changed functions, besides the route.
- The native printer ignores `YieldFlag` and `Timing`; a rewrite may drop them. Every Mirror diamond
  head has YieldFlags before its branch: refusing them folded 3 of 1,753.
- A quick look at what a lift change does to one site: `GBAA_*` env-gated eprintln + `std::process::exit`
  right after the step, run under `just capped -- target/release/gbaa-lift …` (Mirror: 38 s to that
  point, against 8 min for the whole lift).
