---
title: Running Emerald's native route against a lift
hook: wf lift reuse, stage timings and what to compare after a speed-up (2026-12-28)
---

## Timing the factory checks

Run `GBAA_LIFT_TIMINGS=1 gbaa native-route emerald` twice. Look for
`gbaa-recompile cache` in stderr (the lift is `gbaa-read`'s, which keeps its
own, since 2027-01-01). A miss can still hit the individual passes. The tool build, the two generations,
Cargo, first-stop and route-check each report wall time. Some overlap.
In particular the play build and lift can run concurrently, and the
two Cargo builds share a target directory.

- On 2026-12-28 a repeat took 30 s, including the 5,400-frame comparison.
  With the generator tools built, both generations missing, cached
  analysis passes and identical generated sources, it took 99 s. The
  native lift wrote its output in 45 s. A changed generated source can
  still mean a substantial Cargo build.
- `gbaa pret-score-ci` and `gbaa pret-gate` log each generation beside
  its output. Check `out/lift-emerald.log` for the shared lift. A gate
  summary hit skips generation entirely.
- For a before/after comparison, save pristine generator outputs in
  separate folders. Compare the full `src/` trees and `metrics.toml`
  byte for byte. In `report.txt` only the heap elapsed seconds should
  differ. First-stop adds its own results to reports and metrics.
- On a cold lift the biggest remaining cost is function-address flow.
  The round order matters because each function can change what a
  subsequent one reads. See [flow measurements](fnref-flow-emerald-memory.md).
  For the cache keys see [the harness](../harness/README.md#reusing-generated-crates).

## Earlier runs

- The route: `units/emerald-native.toml`'s header. On sparkle (2026-11-28,
  readable/lift-proto-two-forms): `just lift` (lift and build, 600 frames)
  about 60 min with a queue; `just recompile ROM out/emerald-play --timing
  native --name emerald-play` then `just build-recompiled out/emerald-play`
  about 15 min; `target/release/route-check --native
  target/recompiled/release/gbaa-native-emerald
  target/recompiled/release/gbaa-emerald-play units/emerald-native.toml
  --name emerald` about 2 min for 5,400 frames.
- Frame 977, EWRAM 0x0202019b differing (sTempTextPrinter's +0xf) means
  the holes file lacks the text printers' padding as `[[garbage]]`:
  sparkle's mods (copied from quack, at 066d9b6) did, though
  native/emerald-native-route was recorded done. Added in mods c3cb618.
- A lift's names can be swapped without touching `$GBAA_DATA`: `gbaa-lift
  --names DIR` replaces the default folder, so a copy with one file edited
  measures a names change beside the lift without it.
