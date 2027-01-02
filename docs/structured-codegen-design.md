# Structured codegen that still matches exactly

How the play build's `crates/codegen` went from v1's `loop { match pc }`
([codegen-design.md](codegen-design.md)) to `if`s and loops, with the frame
hash still the interpreter's at every checkpoint (unit `structured/design`,
2026-10-24, and the group "Structured codegen that matches exactly", all
done). It settles decisions 8 and 10 ([decisions.md](decisions.md)). The
steps below are numbered as the code's module docs cite them; how each is
built is that module's doc. This file keeps why each step is shaped as it
is, what the steps found, and what was weighed and left out. The reviews it
draws on, cited by item ("CF 3" is item 3 of structured-control-flow.md's
"What our design should take", "SR", "RT" and "VA" the others):

- [structured-control-flow.md](research/structured-control-flow.md):
  Ramsey, irreducible regions, multiple entries;
- [static-recompilers.md](research/static-recompilers.md): flags, ticks,
  IRQs, indirect jumps in other tools;
- [registers-and-types.md](research/registers-and-types.md): locals, ABI
  summaries, types;
- [codegen-validation.md](research/codegen-validation.md): how to know a
  transformation stayed exact.

## Summary

- **Every step keeps v1's edges.** Structuring changes only which Rust code
  runs the next block, never what a block or an edge does: each edge keeps
  its flag writes, its cycles, its `rt::tick` and its yield `return`
  (CF 1, SR 4). Nothing merges ticks, moves a yield point, re-evaluates a
  condition or copies a block.
- **The structured body runs only from the function's entry, so the
  stack stops unwinding.** The hard problem is multiple entries: after an
  unwind every caller is re-entered mid-function (a resume, CF 3), 9.5
  times a frame in Emerald under v1, and structured code can't be. june
  decided (2026-10-24): **one body per function, and three runtime changes
  in v1 form before the structured emitter** (steps 5–7), so resumes
  become rare rather than interpreted. The resume or so left a frame is
  interpreted to the next entry. Interpreting all resumes, two bodies,
  async codegen and nightly coroutines were weighed and rejected (step 8).
- **Reducible functions get Ramsey's translation; irreducible regions stay
  `loop { match pc }`** as one collapsed node (CF 1, 2). 99.9% of Emerald's
  functions and 99.5% of modern GCC's are reducible.
- **Registers and NZCV in function locals need no ABI trust** (RT 2), but
  in this build they cost far more build than they win, so they stay off
  (step 9).
- **Validation is one narrow check per transformation** (VA 1–7), no SMT.

## Measured: where build time and resumes go

Build time is LLVM's: on Emerald's part p07 (2026-10-24, quack, rustc
1.99.1) the front end (`cargo check`) took 4.7 s of a 60 s release build.
Statements the front end no longer sees save memory, but time only comes
from giving LLVM less or simpler IR.

Most resumes are not yields. This doc first guessed that most unwinds were
IRQs and the frame end; a spike (branch `spike/guest-stack`) showed most
cascade from calls that come back somewhere other than their return site,
nearly all in the m4a sound engine's hand-written code (SoundMainRAM's
overlay chains in IWRAM, and `MidiKeyToFreq` calling `__umul3232H32`
through a Thumb-to-ARM stub). Taking IRQs and the frame end without
unwinding removed only 22% of the resumes; settling those calls in place
removed the rest. With steps 5–7, Emerald's new-game route went from 9.5
resumes a frame to 1.0, the compiled share staying 99.2% and every frame
hash equal.

## The steps

Each is exact on its own and keeps the frame hash the interpreter's at
every checkpoint of every route. A function a step can't handle keeps the
previous step's form, counted in `report.txt`.

### 1. Drop register writes overwritten in the same block

(RT 1; `analysis::ir::regs`.) Nothing between two writes of a register can
read the first, so dropping it is exact. It removed 307,565 of Emerald's
687,497 register writes, and front-end memory went down ~5% a part, but
build time didn't move: LLVM was already deleting most of these stores.

### 2. Exact flags on the yield path

(SR 2, VA 5; `analysis::ir::flags`.) Flag liveness follows a function's
static edges, but an IRQ can be taken at any tick, and Emerald's `IntrMain`
saves the interrupted CPSR to the IRQ stack in IWRAM. A flag write
liveness dropped on that edge leaves a stale flag in memory, which the
frame hash can't see; a memory compare can. So each tick's yield branch
writes the flags liveness dropped there. Liveness on and off have the same
tick points, so their exact states must be byte-identical; at the 10
checkpoints of Emerald's two routes they matched even before the fix (a
frame boundary rarely follows an IRQ taken at a stale flag), and only
every 50th frame of the new-game route found one (frame 950, 7 bytes).

### 3. Each function's CFG, its loops and regions

(CF "Measured"; `codegen::cfg`.) A block no edge reaches can't be placed in
a structured body, so it can only be reached through the dispatcher. One
such block per modern-GCC ROM, Anim_FourPetal's, is explained in `cfg.rs`.
Splitting every irreducible region instead of collapsing it would copy at
least 529 instructions on Emerald and 5,362 on Rogue.

### 4. The structuring plan and its check

(CF 1, 2, 4, 5; VA 2; `codegen::plan`.) Ramsey's "Beyond Relooper" over the
dominator tree, with Cheerp's `if` for non-merge children, and a structure
check after CompCert's Linearize pattern on every plan at recompile time.
A merge node is one with two or more forward *edges* in, not predecessors:
agbcc's `if (x) f();` is `beq` over a `bl` whose return site is the
`beq`'s target, two edges from one block, so the target needs a labeled
block. Every function of Emerald, Rogue and Imperium plans and passes the
check; the deepest printed nesting is 177 (a Rogue function). Rust nests
that deep fine, but rustc's front end recurses on it, so a function past
`MAX_INDENT` stays v1.

### 5. Calls settled where they're made

(SR 5; `rt::settle` in `runtime::dispatch`.) A call whose callee comes back
with a key other than its return site runs the dispatcher nested at the
call site until the guest reaches the return site with the caller's sp
and mode. It is wider than calling only function entries the table has:
the resumes come from the sound engine's overlay and stub calls, which a
table-only settle misses. The same blocks run in the same order with the
same ticks; only the host stack differs.

### 6. IRQs and halts inside the tick

(SR 3; `rt::yield_at`.) When a tick finds an IRQ takeable or the CPU
halted, it runs it in place, as gbarecomp does, nested until the handler
returns to the edge's key. The IRQ is taken at the same tick with the same
state, so this is exact. In Rogue and Imperium most of these still unwound
until step 7: they wait in `VBlankIntrWait`, and a halt's nested run idles
into the V-blank, which is the frame end.

### 7. The guest on its own stack

(`desktop/src/coro.rs`.) The frame end was the yield left every frame.
Instead of unwinding to reach the front end, the guest runs in a
`corosensei` coroutine and the tick that finds the frame over switches out.

- **`&mut Machine`.** The machine is owned through a raw pointer
  (`Box::into_raw`); the front end touches it only through the pointer the
  guest hands out at the switch. The spike kept its own `Box` instead,
  which is UB under Stacked and Tree Borrows.
- **State load and rewind** drop the suspended guest (its frames have no
  destructors) and start again from `cpu.pc`: one resume each, accepted.
- **Stack size.** Every route writes at most 10,240 bytes of the guest
  stack (Rogue, nesting 5, 2026-10-25); the 1 MiB stack has a margin of
  100 times, with a guard page below it.
- **Platforms.** `corosensei` covers x86_64 and AArch64 on Linux, macOS and
  Windows (the desktop and the Deck), and builds for
  `riscv32imac-unknown-none-elf` with a static stack (the ESP32-P4).
  `riscv32imc` (ESP32-C3) didn't build. Xtensa (ESP32-S3) isn't supported:
  a FreeRTOS task or a hand-written switch of about 30 lines, when the ESP32
  work gets there.

The resume left, once a frame, is m4a's `SoundMain` (0x082df05c) resumed
at 0x082df09f, inside the V-blank IRQ's handler: it jumps to `SoundMainRAM`
in IWRAM with a `bx` codegen doesn't see as a call, and that returns into
the middle of `SoundMain`.

### 8. Emit the plan

(CF 3; `codegen::lower`, `codegen::emit`.) Each plan prints as `loop`,
labeled blocks, `if` and `match`. The dispatch table holds function entries
only (and every block of overlays and of functions still in v1 form); the
structured functions' other block starts are a lookup-only table, so the
fallback doesn't record resume keys as decision 6's seeds (in the spike,
resume keys filled the seed slots). Structured and v1 builds draw the same
hash at every frame of the four Pokémon routes; their exact states differ
in Rogue and Imperium only in `Bus::open_bus` and `Machine::prefetch`,
which the interpreter keeps and compiled code doesn't (the structured
build interprets a few more instructions, so the interpreter last ran
somewhere else). LLVM got simpler IR: p07 builds about 15% faster.

**Weighed and rejected (june, 2026-10-24):**

- *Resumes interpreted, won back by the first versions of steps 5 and 6
  after the emitter* (the default this doc first proposed): the share
  drops 6 points meanwhile, and they would not have won it back. The
  frame end would still unwind, and a settle that only calls table entries
  misses the sound engine's overlay and stub calls, where most resumes
  come from.
- *Two bodies* (structured at the entry, v1's `loop { match }` for every
  other key): no runtime change, but every function's code twice, the
  thing phase 1 fought, and a confusing base for readable output.
- *Async codegen* (every function an `async fn`, every tick and call an
  `.await`, our own executor; measured in
  [async-codegen-spike.md](research/async-codegen-spike.md)): exact, and sound under Miri if
  generated code re-derives `&mut M` from a raw pointer after every
  `.await`. But p07 converted to it built in +5% time with +55% peak
  memory (1.16 GB against 0.73 GB) and 60× the metadata. 69% of Emerald's
  53,500 call sites cross part crates, where a caller can't name its
  callee's future, so they go through a type-erased frame arena at 1.4–4.5×
  v1's cost a call in a toy. And resumes come back after every state load
  and non-local return. Its one advantage: no second stack, so it runs on
  any ESP32.
- *Nightly coroutines with resume arguments*: the same lowering as async.
  Handing `&mut M` out at each `yield` and back at `resume` compiles with
  no unsafe, but stable async can do the same through a `Cell` slot, and
  `Coroutine` has no stabilization in sight (same file).

### 9. Registers and NZCV as function locals

(RT 2, 3, 7; VA 6; `codegen::locals`.) No register write is dropped across
a tick, even a dead one: the IRQ entry pushes r0–r3, r12 and lr, and C
handlers push the rest, so every register's value at a yield can reach
memory.

**Stopped (2026-10-25): locals cost far more build than they win, so they
are built but off** (`gbaa-recompile --locals`; june, 2026-10-26,
d/registers-rust-locals-cost-58). On p07 they cost +58% build time, +87%
memory and +46% object size, and the new-game route ran no faster. Why:
each of Emerald's 153,000 yield paths writes back and reloads about 10.6
locals, so every tick is a merge point for every held register, and LLVM's
SSA graphs grow with them. LLVM 23.1 (rustc 1.99.1) crashes in
`SLPVectorizerPass::vectorizeStoreChains` on part p37 in this form at any
`RUST_MIN_STACK`; p37 at `opt-level = "s"` (no SLP vectorizer) builds.

What could still make it pay, if the ESP32 ever needs the speed: hold
locals only in functions with no tick inside a loop, or only in the hot
ones a profile names. The object grows 46% either way the yield paths are
printed, which the ESP32's flash would feel too. Whoever turns locals on
owes the routes, CPU suites and own-state-check with them on.

## Validation

- **The reference for a codegen transformation is v1's output, not the
  interpreter** (VA 1). The interpreter ticks per instruction and compiled
  code per block, so their states differ at every IRQ even when the frames
  match (VA, "Measured": 25 to 983 bytes of the exact state at frames 300
  to 1500 of Emerald). v1 and every transformed form share tick points, so
  their states must be identical at every tick. The interpreter stays the
  reference for instruction semantics (`sst`, `sst-ir`, `sst-gen`) and
  for frames (routes).
- **Per-function differential runs from real entry states** (VA 4;
  the tool went once it had its answer): two configurations of one function from recorded,
  mutated entry states, comparing the full state, the bus trace and the
  ticks. One configuration that alone fails names the transformation; it
  is finer than a frame and needs no route.
- **`sst-gen` on sequences** (VA 7): random multi-instruction blocks and
  short functions through generated Rust against the interpreter, timing
  calls included.
- **A block-timed interpreter mode** (VA 1; `--interp-blocks`, `just
  block-timed-states`): the fallback ticks once per compiled block, as
  compiled code does, which makes the interpreter a full-state reference
  for codegen too, the only one that can catch a bug v1 and a transformed
  form share. A transformation that moves ticks must keep `EXTENTS` where
  its ticks are.
- **Not now:** full-state co-simulation at every tick with page hashes
  (VA 3) waits for a divergence the differential runs can't narrow; SMT
  on blocks (VA 8) for a block rewrite random testing can't reach.

## Left out, and why

- **Node splitting** for irreducible regions: copies 529 instructions on
  Emerald, 16% of moonbeam, exponential at worst (CF 2).
- **Decompilers' structurers** (DREAM, SAILR, rev.ng's combing, Phoenix):
  they re-evaluate conditions or copy code for readability (CF 4).
- **`#[loop_match]`**: nightly and incomplete; revisit when it stabilises,
  since it would speed v1's form with no structuring (CF 7).
- **Merging ticks or yielding only at back edges**: not exact for us
  (SR 4); only as an experiment the frame hash judges.
- **Decision 10's summaries**: with locals off they would only trim a
  call's write-back and reload (RT 5).
- **Stack slots in locals, type recovery**: the stack is guest memory, and
  types buy nothing exact (RT 6).
- **QEMU's split NZCV layout**: a separate change to `Cpu`, only if a
  profile shows the CPSR updates (SR 6).
- **A direct-indexed key table**: the dispatcher runs 33 times a frame;
  its binary search isn't the cost.
