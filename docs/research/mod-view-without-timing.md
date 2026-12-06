# The mod view without timing, played side by side

mod/no-timing-flag, 2026-10-30. Should a played build keep mGBA's timing
model all the time, or only as the oracle for checking the decomps? The
answer, instant to play and exact to check, is decision 11
(`docs/decisions.md`); this page is what the comparison showed and what
the split costs.

`gbaa-recompile --timing instant|static|exact`:

| mode | what a block costs |
|---|---|
| **exact** | mGBA's model: fetch waits from `WAITCNT` at run time, each data access by the memory it hits, the prefetch buffer's overlap after each memory instruction |
| **static** | one constant per exit: the instructions' listed cycles at the cartridge waits games set (`WAITCNT` 3/1); data accesses free |
| **instant** | every fetch as if the buffer always had it ready: the fastest the CPU goes, like an overclock; data accesses free |

Dropping timing took 15% of the lines out of Kirby & the Amazing Mirror's
readable build: every address on a memory access, every stall and fetch
cost, and the literal-pool reads.

## What changes in play

Kirby & the Amazing Mirror, every function readable, the timing lab's
route (4500 frames, the same input), each build against exact:

- **static** behaves like the timing research's "zero" variant (stalls and
  data costs deleted): a little slower than real at the title, one lag
  frame more, and the RNG differs for about a hundred frames, then
  catches up. 136 frames look different, not the research's 1, because
  static also charges a branch not taken as taken and prices boot's
  fetches at the game's `WAITCNT` before it writes it.
- **instant** runs faster than the real GBA. Kirby waits for V-blank, so
  most of that is idle time, but the in-game lag frame at 1505 goes away
  (Kirby's jump starts on time, so his hop goes higher), the RNG's
  frame-by-frame draws shift for good, and the CPU-driven helper Kirbys end
  up somewhere else from about frame 3700. Played, it couldn't be told
  apart, except that it felt more responsive.
- Most sound samples differ in both, because a register write landing a
  few samples earlier shifts what follows.

These runs had the interpreter at exact in every mode; since 2026-10-31 a
build's interpreter fallback follows the build's own timing
(`runtime::Timing`), so a rerun won't give these numbers exactly.

## Is instant ever impossible on hardware?

No, on this route (2026-10-30, the same two runs probed with a Lua
script). Every difference comes from which frames lag:

- The main loop waits in `VBlankIntrWait` and then for V-blank to end, so
  game logic runs at most once a frame in both builds. The four V-blank
  upload steps never ran past V-blank (`0x030035D4` was `0xFF` every
  frame), so nothing was torn or skipped.
- Lags: exact at 1–5, 7, 39 and 1505; instant at 1–4, 6 and 38. So instant is
  one logic pass ahead from frame 7 and two ahead from 1505.
- The RNG (`0x030068D8`) draws the same sequence one frame earlier from
  41 to 1504. The helpers (`0x02020EE0 + i*0x1A8`) match exact one frame
  later through 1832–1990, and from 3546 really go their own way: two
  passes ahead, the game's own per-pass counters are out of phase.
- The sound lines up with exact's shifted by a frame (0 after 1505), and
  stays about 12 samples (0.75 ms) earlier, likely the sound timer starting
  earlier in boot (not checked).

Where instant could show more: a busy scene whose uploads overrun V-blank on
hardware (instant would lag less), the `VCOUNT` polling in boot (only around
the corrupted-save screen), and the link cable (Timer3). Not checked:
those, boss fights, and the cause of the sound offset.

## What the split costs

- A cut is printed in its build's form: an instant cut has no addresses
  and doesn't compile into an exact build, so a check of an unedited cut
  needs one made with `--timing exact`.
- Netplay peers and recorded inputs (TAS, routes) are frame-timed: both
  sides run the same mode, and a recording made on mGBA drifts on instant.
  Play builds are all instant, so peers match.
- Another game may lean on timing Kirby doesn't (mid-frame raster
  effects, timed busy loops, a timer as RNG, slowdown it was tuned
  around): look at each in instant, and mod timing back in where one
  needs it.
