---
title: Finding what a native lift does wrong inside the frame it stops in
hook: route-check to the frame before; then an eprintln or a store watch in a copy of the crate, built into target/recompiled
---

WarioWare's frame-130 stop (native/warioware-stop-80f0669, 2026-12-07): three
causes in a row, each found in minutes this way once the lift was built.

- **Frames before the stop.** `route-check --native` fails at once on a
  program that stops; it compares nothing. Copy the route to /tmp with its
  checkpoint's `frame` set to the frame before the stop and run that: a pass
  there means the cause is inside the stop's frame.
- **Where the play build goes.** The interpreter reaches the same code at
  another frame and timing (`gbaa-interp ROM --frames N --timing instant
  --trace ADDR`: r0-r3 and lr only), so it shows what sane arguments look
  like, not the native run's.
- **Print from the lift.** Copy `out/lift-<game>` to /tmp, add an
  `eprintln!` in the function (its locals are named as the guest's
  registers), `just build-recompiled /tmp/copy guest-pc` (2-3 min under
  `just long start --mem 7G`; it overwrites target/recompiled's binary, so
  rerun `just lift` after), run `target/recompiled/release/gbaa-native-<game>
  --headless --frames N`.
- **Who wrote a word.** In the copy's `src/main.rs`, a `panic!` at the top of
  `st8`/`st16`/`st32` for the address and a value other than the expected
  one: the native-stop line names the function stack. Leave out boot's
  copies (they store the ROM's own words).
- Hand-written ARM in RAM copies (sound drivers) breaks the usual
  conventions: lr saved in its own literal, r4-r12 read as the caller left
  them. Look at `just dis ROM ADDR LEN --arm` of the copy's source first.
