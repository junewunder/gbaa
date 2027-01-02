# Why GBA timing can't be baked in, shown on Kirby

research/why-timing-is-runtime, 2026-10-30. In exact timing every load in
the generated code carries its ROM address (`m.get(0x0803_ee2c, …)`), and
some lines are `rt::stall(m, 8, 0x0803_ee5a, false)`. Why can't the
recompiler work those costs out ahead of time and print a number? And is
"exact timing ahead of time" the halting problem? An experiment answered it
(Kirby & the Amazing Mirror, 4500 frames of a fixed route); its code was
deleted once it had, and is at the tag `before-new-lifter-2026-12-31`.

## What the address is for

The prefetch buffer keeps fetching the next instructions from the
cartridge while the CPU waits on something else, so what a load costs
depends on how far ahead the buffer already is. The runtime keeps the
address the buffer has fetched up to, and each `m.get(at, …)` and
`rt::stall` compares it with `at` (mGBA's `GBAMemoryStall`, our
`Waits::stall`). The address is the only way the runtime knows where this
instruction sits relative to the buffer.

## What the experiment found

- **Most sites always cost the same.** 98.7% of the 36.7 million memory
  instruction runs were at sites with a single cost. The few that vary do
  so because of how full the buffer was (m4a's track loop, reached after
  different instructions) or which memory the pointer hit (a byte-copy
  loop called with a RAM source and a ROM source). `WAITCNT` hardly
  matters: Kirby sets it once in boot.
- **A full buffer is the expensive case**: it has no room to use the
  load's wait, so that time is lost.
- **Baking one number per site changes nothing visible on Kirby.** Each
  site's most common cost, learned from frames 1–3000, gave all 4500
  frames byte-identical, the same RNG and the same lag frames, including
  1500 frames of ground the table never saw; only 296 of 2.4 million
  sound samples moved.
- **Getting the big thing wrong does show.** With the buffer off, 1,866
  of 4500 frames differ: boot finishes 49 lines later on frame 6 (a
  mid-screen change in its simplest form), a lag frame at 260 shifts the
  RNG, two more lag frames follow, the helper Kirbys wander elsewhere, and
  the music runs a frame late. Kirby himself ends where the real run does:
  he is driven by the input, and the game waits for V-blank.
- **Only a table keyed by runtime values is exact.** Of tables filled from
  the run itself and priced against it, only site × buffer lead × address
  × `WAITCNT` priced every run right. Buffer lead and address exist only
  while the game runs, so that table is `Waits::stall` written out as
  data: it still needs the address to find the buffer lead, and still has
  to move the buffer on after each access. Even keying on the path in
  doesn't settle it, since the previous instruction's own cost depends on
  its pointer.

## Is it the halting problem?

Not the cost, but the inputs. The cost of one instruction is a small,
decidable function of (site, buffer lead, data region, `WAITCNT`). The
total time of a program is undecidable in general, but no recompiler
needs it: it adds costs as it goes, as the GBA does. Knowing ahead of time
which row each visit uses is where it bites: "does this pointer ever point
at the cartridge?" is a question about the values the program computes,
which by Rice's theorem no analysis answers for every program. An
analysis could prove most sites constant, but most isn't exact, and the
oracle is byte-for-byte against mGBA.

## Caveats

The runs are in the interpreter, not the recompiled build; both price
stalls through the same `Bus::stall`, so the results carry over. The model
is mGBA's, not measured hardware. One game, one route of 75 seconds;
Kirby waits for V-blank every frame and has slack most of the time, which
is why small errors vanish. A game that reads a timer for its RNG, or
splits the screen mid-frame from a busy loop, would show a baked cost.
