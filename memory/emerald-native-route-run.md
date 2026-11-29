---
title: Running Emerald's native route against a lift
hook: lift with forms ~60 min, play build ~15 min, route 2 min on sparkle; sparkle's mods lacked the [[garbage]] (2026-11-28)
---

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
