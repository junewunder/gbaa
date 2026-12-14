# Hole report: what blocks a native build of each game

The findings behind the hole report (`just holes ROM`, `gbaa-holes`,
`crates/hole-report`): what the holes of the corpus (`holes/corpus.toml`)
turned out to be when looked at one by one, and why each is a hole or
isn't. How the report works is its module doc (`crates/hole-report`) and
`just holes`' comment; what counts as a hard hole is
`analysis::holes`' module doc and `codegen::native::HoleKind`. The
current counts, a row per game, are `just holes-all`'s table; each unit
that moved them has its before and after in its evidence in
wfactory 1's archived tracker (`docs/factory.md`, last section).

## Summary

- **Most of the first count was roots discovery lacked, not code a
  native program can't express.** Calls through a register to addresses
  discovery didn't know as starts (m4a's routines called through its
  tables, code the games copy to RAM with their own loops) were the
  commonest hard hole in five of the eight first games. Three units took
  them out: discovery takes the run's call targets as starts
  (`native/disc-run-call-targets`), the RAM copies are found with the
  run's evidence (`native/disc-ram-copies`), and Recovery takes m4a's
  `mov r12, lr` … `bx r12` as a return (`native/recovery-saved-lr-return`).
- **What's left is mostly indirect jumps Recovery leaves unresolved,
  most never reached by any run:** coverage runs ("Coverage runs",
  below) tell real tables from dead code. The reached ones are jumps
  into RAM code and a few real switch tables Recovery misses (Rogue's,
  moonbeam's). The summaries' holes were mostly the analysis being too
  cautious ("Functions that change r4-r11 or sp", below); what remained
  were real convention breaks in hand-written code, or data taken for
  code.
- **The flash library's stack routines are hardware-library calls, not
  holes** (`analysis::flash`, `native/flash-stack-standin`). Five games
  ran code from RAM that changes; only Emerald Rogue's mixer, stamping
  templates into its loop, still does (`codegen::variants`; the native
  lift's `codegen::patches`, native/lift-patched-iwram-loops, as
  Imperium's does).
- **The controls hold:** WarioWare's IWRAM helper (0x3000468, `sub lr,
  lr, #24`) and its twin (0x3000474, site - 20), copied from ROM
  0x080007e4, are the only return-address arithmetic not resolved; one
  hand-written stand-in covers both. moonbeam's `__gnu_thumb1_case_uqi`
  and `_uhi` are found statically and resolved (Recovery resolves each
  `bl` to them as a jump), and its interworking veneers (`bx pc` then
  ARM) are calls the tool follows.
- **Kirby: Nightmare in Dream Land switches stacks** ("Kirby:
  Nightmare's task switcher", below).
- **Busy-wait loops that call functions** (Emerald's `DoMapLoadLoop`
  case, settled in `docs/decisions.md`, "Spin loops", and
  `busy-wait-loops.md`): with the press script, found only in Emerald
  Rogue, in `LoadMapInStepsLocal`, `FreeTempTileDataBuffersIfPossible`
  and `CB2_NewGame`. The coverage runs find more in Rogue and Emerald:
  map loads the press script never reaches.

## Why the report's count differs from the lift's

The report's hard holes are the lift's (native/holes-match-lift): it
runs `codegen::native::lift` holes-only. Three differences remain, each
right:

- **What only a run shows isn't in `hard`.** Return arithmetic
  (WarioWare's two), RAM code that changed (Rogue's mixer, Imperium's)
  and calls to non-entries are counted beside it. The lift can't see
  them; its build would run into them (the first stop).
- **Copies only a run finds are holes until the holes file has them.**
  Minish Cap's "no code" holes are its veneers into IWRAM code it copies
  itself: the report prints the `[[copy]]` tables that fill them, and
  counts them, as the lift does, until the file takes them.
- **The flow's callee sets.** The whole lift's second summaries take each
  indirect call with a complete callee set as calling exactly those; the
  holes-only lift has none (as with `skip_fn_flow`, or a flow that
  doesn't settle, Emerald's). In Minish Cap (0x080af909) and Kirby & the
  Amazing Mirror (0x0814fa89) a function then reads r8 at entry through
  such a callee and returns it: a summary hole the report doesn't count.
  `--flow` runs the flow too and counts them, at its cost: 18 minutes
  each for those two (2026-11-14), the same holes as the whole lift,
  line for line. The table is without it, as the flow costs more than
  the rest of the report.

## With the run's call targets

`gbaa-holes` discovers the ROM a second time after the run, with every
ROM target of the run's calls through a register as a function start
(`analysis::discovery::discover_with`). Two things made that work:

- **All the targets, not only the missing ones.** A start the pointer
  scan found the first time (Kirby's `ply_goto`) is lost when a new root
  reaches it first by a tail `b`: code at an instruction start the scan
  only takes when a pool loads it. Every target is code the run called,
  so all are confirmed starts. Only calls through a register: a
  far-jump `bl`'s target is inside a function, and taking every call
  target cut those (moonbeam's undiscovered bytes went from 438 to
  4,932).
- **A copy source ends at a run root.** m4a copies `SoundMainRAM` to
  IWRAM 2 KiB at a time (`CpuCopy32` of the buffer's size), so the copy
  reads on into `SoundMainBTM`, `ply_fine` and their neighbours, which
  run in ROM. Copy sources are data to discovery; with run roots, a
  source ends at the first one inside it.

What the run's targets were: m4a's command table
(`gMPlayJumpTableTemplate` and its copies in RAM: Emerald, both Kirbys,
Minish Cap, Rogue), leaf routines without a `push {lr}` that the scan's
score passes over, and WarioWare's pointers computed at run time (three
targets no ROM word points at). The lifter takes no run roots; the scan
finds the table (native/m4a-ply-table-entries).

## Coverage runs

`gbaa-holes ROM --cover holes/coverage/<game>.toml` plays the coverage
runs each file lists after the press script; each file's `[[jump]]` list
is the per-game record of which unresolved jumps are reached and where
they go.

What the reached ones were, when the coverage runs were first made:
m4a's returns through r12 (taken by Recovery since
`native/recovery-saved-lr-return`); Minish Cap's two-instruction veneers
into the code it copies to IWRAM itself (0x0800029e-0x080002f2,
`CheckBits`, `CalcCollisionStaticEntity`; the walk reached 12 the press
script didn't); real switch tables Recovery misses (four in Rogue,
reached only from the owner's save, five in moonbeam); and jumps into
RAM code (WarioWare's 0x080efe76, Rogue's `SoundMain`, Kirby:
Nightmare's IWRAM 0x030010f8 back to ROM).

Unreached by everything include, where named, the GameCube multiboot
handlers (Emerald, Rogue), `__make_dp` (libc's soft-float, Emerald and
WarioWare), `IntrMain`'s and `__start`'s tails, and most of Rogue's; a
coverage-guided run, or saves further into Rogue, is what would settle
them.

## Kirby: Nightmare's task switcher

Nightmare's three CPU-state holes are its object-task switcher, ARM
routines at 0x08000234-0x080002a4 (resume at 0x08000244, `mov sp, r2`;
yield at 0x08000278 and exit at 0x08000298, `ldr sp, [r3]`), reached
from Thumb by `bx pc` veneers. Each object's task has its own stack (64
slots of 0x100 bytes in EWRAM from 0x0203bf00) and is run once a frame:
a typical task is `loop { update(); yield(1) }` (0x080093fc). The holes
file's `why` fields say what each routine does.

A byte scan finds 11,063 Thumb `bl`s to yield and 232 to exit. sp is
already a parameter and the stacks RAM bytes, so the guest side is a
store and a load; the host stack is the hole, since a yield must keep
the task's frames while the scheduler goes on. So the stand-in runs each
task's lifted code on a stackful coroutine (`corosensei`, as
`crates/desktop/src/coro.rs`), keyed by its saved sp; a state machine
would split functions at 11,063 sites. No other corpus game switches
stacks (the Amazing Mirror doesn't); the rule finds one anywhere
(`native/task-coroutines`).

## Functions that change r4-r11 or sp

`codegen::saves` runs each function abstractly; the lift keeps every
caller's r4-r11 and sp in its own locals and passes only r0-r3
(`Regs::call` zeroes the rest). On 2026-11-06 the report counted 31
functions returning with r4-r11 or sp changed. By cause, each read from
the disassembly (Emerald's by pret's map and source):

- **Too cautious:** a pop and return under one condition (`ldmhi sp!,
  {r4, r5, lr}; bxhi lr`, libgcc's `RETLDM`; `ldmdbeq r11, {r11, sp,
  lr}` in `IntrSIO32`, librfu_intr.c), mostly moonbeam's; an ARM `ldr
  r4, [sp], #4` (newlib's `strcmp`), the load's rotation by the
  address's low bits not known to be 0.
- **A value it couldn't follow:** a loop counter's first value reaching
  past the loop (modern GCC's `strh` at sp + counter + 18) and killing
  two save slots.
- **Real, unobserved:** hand-written scratch use, every caller saving
  r4-r11 round the call (TMC's `player.s`).
- **Real:** register parameters and results: TMC's
  `ClampPlayerVelocity` (r4, r5 from `AddPlayerVelocity`), WarioWare's
  copy loop 0x080efe51 and ARM mixer 0x080f0ab0 (r4-r7 in), libgcc
  ieee754-df.S's denormal paths entered by `bleq` (r4, r5 out to
  `__muldf3`, `__divdf3`; every game's, `runtime::softfloat`).
- **Not code:** data the pointer scan decoded as Thumb
  (`sDodrioHeadToColumnMap`, `sAreaMapScreenSizes`).

The fixes: the run keeps, per guard, a state where it holds and one
where it doesn't; the entry sp is word-aligned and a pure op of
constants folds. A return with r4-r11 changed is no longer hard in
itself: the summary records what it changes (`Summary::changes`), and
the hard holes are the reads that see it. A function that keeps them
and reads one as it came is mostly agbcc building a word byte by byte
in an unset register (`ands r4, r0; orrs r4, r1`, `ply_xwave`), but not
always: TMC's `sub_080086D8` keeps them and takes r8 and r11 from its
`player.s` callers as parameters. Each real one is a stand-in to write
(`[[standin]]` in the game's holes file).

## Entry reads of r4-r11

The summary's run follows which bits of each value may hold r4-r11's
entry values (`V::Part`), and sorts each use of them into the kinds
`codegen::saves::summary` documents: read at entry (hard where a pointer
call zeroes the register), taken from the callers (soft: every call the
lift prints passes it; the holes file's `[[takes]]` names the pointer
calls that must), masked away, only jumped into, or the caller's frame
pointer. What the cases taught:

- **agbcc's partly built word.** A struct of bytes built in an unset
  register and stored whole carries the register's other bits into
  memory: its padding. Hard, rightly (Emerald 0x080852d5, Metroid
  0x08073ce5; modern GCC's too, below).
- **A branch on a certain constant goes one way** (native/nightmare-
  entry-reads). agbcc's `if (best == -1) { best = i; low = …; } else if
  (low > …)` reads `low` (r6, still holding the r8 the prologue saved)
  only once `best` is set; at the merge `low` was unknown (Nightmare's
  0x08064759 and 0x080647fd). Certain means made of constants in the
  function, through no load from memory, and kept by every call since.
- **An entry value only returned in r0-r3 is a hard hole, not a take**,
  so its readers store what they read. One returned exactly as it came
  on every return (m4a's `MPlayMain`, `pop {r0-r7}; mov r8, r0; …`) is
  the caller's own register (`Summary::echoes`).
- **No constant stand-in is exact for Metroid's save writer**
  (0x08073ce5): its r9 is the sprite updater's, three calls up and
  through its AI table, 0x082b0cac or 0x8000001c by the loop.
- **A chain can be long.** Minish Cap's ZeldaFollowAction (0x08060ba1)
  reads r5 as it came; the chain runs through ROM and its IWRAM entity
  loop up to AgbMain's task call, which has r5 = 255: 24 `[[takes]]`
  entries, two of them across code contexts
  (native/lift-takes-across-copies).
- **A jump into another context passes every register**
  (native/ram-jump-passes-regs): WarioWare's sound driver's `bx r0`
  (0x080efe6d) through the loader's table into six IWRAM routines that
  read r4-r11 its callers set.

### A context save isn't a use

`native/moonbeam-taker-chain`, 2026-11-13. Once calls passed registers
(`native/metroid-entry-reads`), moonbeam's hard holes went from 11 to
503 (at 4fb9a5cf), with two roots:

- moonbeam, 499 of its 500: newlib's `setjmp` (0x0803830d, a `bx pc`
  veneer to ARM `stm r0!, {r4-r12, sp, lr}`). It stores all of r4-r11,
  so it took all eight, and every function above it took what it hadn't
  set.
- Rogue: 0x081b42e1 keeps a two-byte struct in r11, never set ("Three
  entry readers explained", below), a real use, of 57 functions' r11.

So one unconditional ARM `stm` of r4-r11 with sp and lr through another
register, each of r4-r11 whole and still as it came, in a program that
has the matching restore (an `ldm` of the same register list the same
way, `longjmp`'s `ldm r0!, {r4-r12, sp, lr}`), is a save, as a `push` is.
Everything else stored through a pointer is still a use: the same `stm`
with no restore in the program, a restore of other registers or the
other way, a list without sp and lr, a register changed before it is
stored, or bits of one stored alone (Metroid's save writer: half of r9
into a save buffer). Two limits. A Thumb `setjmp` that moves r8-r11
through low registers isn't one instruction and stays a taker. And
nothing shows that no other code reads the block's words as data (a
collector scanning a `jmp_buf` for pointers would): natively they are
the zeroes `Regs::call` gave.

**A broken chain's hole is its reader's.** A function entered through a
pointer that only passes a register on uses nothing itself; the zero is
wrong where it is read. So the read at the end of the chain is the hard
hole, once, naming the lowest function it is zeroed through and how
many more, and each pass-on is soft. What the lift passes is unchanged
(a `bl` passes, `call_fn` doesn't, a taker's plain entry stops), so
naming a chain's pointer calls in `[[takes]]` closes it.

## Modern GCC's cold blocks, and `sbcs rN, rN`

`discovery/gcc-far-jump-bl`, 2026-11-13: entry readers that were modern
GCC's far jumps by `bl` into a fragment of the caller's. Two causes.

**A cold block of the caller's, reached by `bl`** (moonbeam's five:
0x0801a081, 0x0801ae57, 0x0801ae5d, 0x0802f111, 0x0802f117). Modern GCC
puts a function's unlikely blocks last, each ending in a call that never
returns, and a function over 2 KB reaches them by `bl`:

```
080195d0: movs r3, #180
080195d2: push {r4, r5, r6, r7, lr}
08019884: bge 0x0801988a
08019886: bl 0x0801a080
0801a080: ldr r0, [r7, #80]
0801a082: bl 0x08033d4a        (never returns)
```

The far-jump probe (decision 5a) reaches no return from 0x0801a080, so
no frame is popped and its answer is "never returns": the `bl` was a
call, the block a function, and the lift entered it with r4-r12 zeroed
(the error routine's argument loaded through a zero r7). Only its place
makes it the caller's. Modern GCC also schedules the body's start ahead
of the push: 125 of moonbeam's 1,050 pushing Thumb starts, the latest
after 7 instructions. The rule that now takes such a `bl` as a jump is
`analysis::vsa::func`'s (functions don't nest), with its limits in its
comment.

**`sbcs rN, rN` after a compare** (Rogue 0x0820c629, r5; Imperium
0x0821e331, r5 holding the entry r8): GCC's 0 or -1 of a condition,
`cmp r3, r7; sbcs r5, r5`. The value is the carry extended to a word
whatever rN held, and the summaries took it for a use.
`codegen::saves::spread` now masks the entry bits away: a soft hole.

## Three entry readers explained

`native/entry-readers-moonbeam-rogue`, 2026-11-14.

**moonbeam 0x08025a29: a tagged value's payload unset** (r8 at
0x08025dec, 0x08025dfc, 0x08025e00; r9 at 0x08025df0). It builds an
8-byte value in r8 (the low word, a pointer for some tags) and r9
(`lsls/lsrs #16` keeps r9's low half, `orrs` puts the tag on top: 0xfff3
here, a NaN's top) and stores both. With the lookup at 0x08025aec
failing (r0 0) and the flags at 0x08025d58 making r4 7, the store is
reached with neither set: a walk tracking r6 finds that path with no
branch on it the function can decide. Not the summary's join: the C
leaves the payload unset for a tag that doesn't use it, and its caller's
r8 (0x08027ff9's, saved by the prologue) goes to memory. The
interpreter (3,000 frames, no presses) enters it 279 times, all on the
failed lookup, never reaching the store. Hard, rightly: agbcc's partly
built word, from modern GCC.

**Rogue 0x081b42e1: a struct's top half passed on unset** (r11 in r0 at
0x081b444c). A recursive fill builds the next cell's `{s8 x, s8 y}` in
r11 as `bics #255; orrs x; ands 0xffff00ff; orrs y << 8`, keeping bits
16-31; on the first pass (0x081b441e to 0x081b4426) they are the entry
r11's, and the callee stores r0 whole (`str r0, [r2, #8]`, 0x081b4322).
Hard, rightly: the padding kind.

**Rogue 0x0826c5e7: a battle script taken for code.** 0x080c52ba,
0x080c6692 and 0x080c706c load it from their pools into r0 for
0x080c3e1c, which stores it as the current script and pushes a
callback. The pointer scan scored it 3 (pooled, three words), and its
decode validated by ending in an indirect jump: `strb r4, [r7, #24];
lsls r1, r6, #4; …; lsls r1, r1, #6; movs r6, #198; bx r1`. A `bx` to a
register last set by a shift left goes to ARM state at an address made
only by the shift, which no switch does (its targets come from a table
or an add): `analysis::discovery::scan::shifted_bx` now fails such a
body. The pret builds' starts: Emerald's and Emerald modern's
unchanged; Rogue's own build loses just this one, a false start by its
ELF.

## Modern GCC's unresolved jumps, by kind

`native/modern-gcc-jumps`, 2026-11-07: every unresolved ROM jump of
Imperium and Rogue, sorted by the code before it. Fixed in
`analysis::vsa` since:

- a switch on a narrowed copy (`lsls r3, r0, #16; lsrs r3, r3, #16; cmp
  r3, #7; bhi`, indexed with r0, an `ldrsh`'s `s16`): the largest kind;
- the frame rule: a table's base or index in a stack slot a call forgot
  (the frame had escaped), or the saved lr a `pop {r3}; bx r3` returns
  through.

Left, and mostly not tables:

- data decoded as code (pointer tables at 0x0828xxxx and 0x0826xxxx);
- libgcc's `_call_via_r0`-`r2` (`bx rN` stubs, calls by `bl`);
- veneers into RAM code (`ldr r3, =ram; bx r3`, ARM `ldr pc, [pc,
  #-4]`);
- calls through a function pointer (an argument, a pointer loaded from
  RAM);
- a few tables: a far-jump default (`bls; bl`) the probe missed, a base
  kept in a high register round a loop.

## The lift's undefined instructions

`native/lift-undefined-insns`: the lift of 2026-11-11 had 47 "an
undefined instruction" hard holes in moonbeam, Emerald Rogue and
Imperium. By the halfword at each and the instructions before it, 46 are
GCC's `udf #255` (Thumb 0xdeff) ending a path it proved can only crash:
mostly after a load through a register proved null (`movs r3, #0; ldr
r3, [r3, #k]; udf #255`, `-fisolate-erroneous-paths-dereference`, on at
`-O2`), some reached by a branch or after a call that doesn't return.
None was data decoded as code by gap decoding, and none is in a
fragment reached by a far-jump `bl`. The 47th was the lift running on
past Rogue's reset routine (`svc 1; svc 0`, `SoftReset`) into its
literal pool. The lifter now plans the traps (`is_trap`) as a `panic!`
naming the address; any other undefined instruction is a hard hole
still.

## What the Stage-A lifter should know

- The hard holes are the lifter's own (`codegen::native::HoleKind`), and
  the report's are the same. `classify`'s `Report` is the run's view of
  each site: reached or not, where it went.
- The run's call targets (`Run::call_targets`, `indirect_calls`) are the
  roots discovery lacks. The RAM copies are `analysis::holes::ram_copies`
  (each an `Overlay`, with the roots it was given), which needs a run; a
  lift of a game that copies code without a BIOS copy discovery folds
  needs that run too (the `[[copy]]` tables), or the same copies found
  statically.
- The flash library's stack routines are `Report::flash`: at each such
  call into RAM, call the `runtime::hw::flash` function its
  `Routine::call` names on `Hw::save`, with the routine's arguments
  (r0-r2) as its slices.
- The reset's and the IRQ handlers' `msr` and `mrs` are recognised
  (`PsrFns`); anywhere else they are CPU-state holes.
- Unreached unresolved jumps are as likely dead as live until coverage
  reaches them.

## Limits

- One route of 5,400 frames per game, from reset, no save file (the
  coverage runs add random walks, saves and Emerald's TAS states). Code
  the route doesn't reach shows only through static finds (Recovery's
  jumps, static return arithmetic, CPU-state instructions).
- The return-arithmetic rule is a heuristic over the run; its filters
  removed every false positive seen (a long-call veneer, a switch in the
  callee, a RAM switch jumping to its ROM original).
- The run's calls are those of `crates/interp/examples/lr_numbers.rs`
  plus jumps through a register just after lr is set (`mov lr, pc; bx
  r0`; `adr lr, …; bx r0` in `IntrMain`).
- The busy-loop rule is a heuristic too: it misses a wait that stores
  each time round (a counter), or one the route doesn't reach.
- **Not measured here:** pointer arithmetic or casts the types don't
  explain (stage B measures it: it needs the typed lift), and behaviour
  that depends on cycle timing (the native-timing play build's to find).
