# LLM pilot: game functions rewritten as plain Rust

Can an LLM pass rewrite lifted functions as plain typed Rust, checked
function by function? The owner's decision was that LLM passes may
alternate with the algorithmic lift, with tests rather than proof. Two
rounds of 20 functions each, every rewrite checked by the per-function
check (`just fn-check`, `crates/codegen/src/native/fn_check.rs`) and then
all 20 together by the native route check. Round one (unit
`native/llm-pilot-metroid`, 2026-11-17/18) was Metroid: Zero Mission from
stage A's lift; round two (`native/llm-pilot-mirror`, 2026-11-24, main at
4ff1b2c1) was Kirby & the Amazing Mirror from a lift with the decomp's
names and types. The rewrites are game-derived and live in the private
`mods/metroid/llm-pilot.toml` and `mods/kirby-mirror/llm-pilot.toml`;
nothing here quotes them. Per-function results are in the units' tracker
evidence.

In both rounds all 20 passed their budgets together, and the lift with all
20 in place passed the route check with no differences in pictures, RAM,
I/O or audio. The route check caught nothing the per-function checks had
missed, but it covers what they can't: it plays on into gameplay with
presses, so every rewrite ran in states the check never made.

## Reading the logic was never the problem

Every function's behaviour was right the first time. What failed was stage
A's calling convention and the ARM's load semantics, all things the lift
carries for free:

- **Scratch registers.** Most functions are compared on all of r0-r3 on
  return, since callers through pointers, or past a summary hole, may read
  any. So a rewrite must leave the original's scratch values: the saved lr
  a `pop {r0}` leaves in r0, a constant address left in r1, a loop
  counter's last value. Metroid's `FixedInverse` written as `0x10000 / x`
  failed on r2, where the division helper leaves the quotient.
- **r8 comes back in r3.** An epilogue that restores r8 through r3 (`pop
  {r3, r4, r5}` then `mov r8, r3`) makes r3 the caller's r8, which stage
  A's interface passes as 0.
- **Where sp is banked.** The lift banks the current sp before every store
  through a pointer or to I/O, and the banked sp is compared, so a rewrite
  must bank the same sp before the same kind of store.
- **Misaligned word loads.** The lift loads a word as the ARM does:
  aligned, rotated by the address's low bits. The check's variants change
  RAM bytes the function read, pointers included, so a pointer read from
  RAM may be odd; a rewrite reading it plainly differs on inputs the game
  never gives, and the check can't tell.
- **Polls.** A loop waiting on DMA's busy bit is `hw::idle` and, on the
  way out, `hw::idle_exit` in the lift; a rewrite has to make the same
  calls in the same order, including none when the first read finds the
  bit clear.

That is half of each rewrite and none of its meaning; it goes away as
summaries narrow what callers read and stage B drops the guest stack.

## What the check can't do

- **A reference that never returns.** A variant's random size set a DMA
  control word's repeat bits, and the lift itself idled forever; the check
  printed nothing for 43 minutes. Fixed by capping a run
  (`native/fn-check-run-cap`), but any reference that can run forever needs
  the cap.
- **Functions past the stop, or off the route.** Only what the run reaches
  can be checked. Input (`--input`) widens it to gameplay, but only what
  one route calls: Amazing Mirror's link code past its init and the pause
  menu stay out of reach, and a function called once or twice gets a
  budget of a few runs.
- **Odd pointer parameters.** The check moves pointer parameters only by
  multiples of 4, so a rewrite that mishandles an odd one isn't seen.
- **Faults that need structured inputs.** In round two a planted
  off-by-four in `IwramMalloc`'s split test (`free > size` for `free >=
  size + 4`) went uncaught in 500 runs: block sizes are multiples of 4, so
  only a free size the random bytes never made tells them apart. A planted
  change to `KirbyGroundFriction`'s sign test was caught at once.

## What round two added

- **The lift alone was enough to read.** Round one read the disassembly
  beside the lift; in round two the lift (typed fields, line numbers,
  conditions as comparisons) was the only read, and the rewrites came out
  right the first time, register traffic included. Round one's patterns
  (plain returns, comparisons, casts, temporaries inline, one bank a run,
  `for`, `match`) became lifter units, which is what made that possible.
- **A quirk kept is a quirk found.** `KirbyGroundFriction` stops a slowing
  speed at 0 from the right only: from the left the sign test compares
  0x8000 with 0xffff8000 and never matches, so friction can push him
  through 0 to the right. The rewrite keeps it and says so.
- **The interpreter disagreed with the lift**, not with a rewrite: in 12 of
  46 scouted functions, on r0 after a `pop {r0}; bx r0` return in a
  function whose summary has a hole (the lift gives r0 back as passed; the
  interpreter, the return address). The check now expects the return
  address there (`native/fn-check-interp-pop-r0`).

## Cost

Round two took about 1 h 30 min in all: scouting 10 min, reading the 20
lifts 15 min, writing all 20 in one pass 15 min, fixes 5 min, the rest
the route check and notes. The lifts read were some 30,000 input tokens
and the rewrites some 10,000 output tokens, 2 to 8 times shorter than
their lifts. The per-function check costs 0.1-0.3 s per 1,000 runs.
