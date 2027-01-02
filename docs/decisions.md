# gbaa design decisions

Settled one at a time with june. Each entry: the decision, the alternatives,
why, the cost, and what would change our minds. How each one is built is in
the module docs of the code it names; the smaller judgement calls
wfactory 1 made are in its archived tracker (`docs/factory.md`, last
section).

## 1. Static recompilation

**Decided:** translate the ROM's ARM/Thumb code ahead of time into Rust, with
an interpreter fallback for code discovery misses. Not an interpreter or JIT
emulator alone, not a decomp port.

**Why:** the project exists because it's fun, and the fun part is the
recompiler. It's also practice for a later Wii recompiler (where interpreting
is too slow). Anything less than static recompilation and june would sooner drop
the project. For GBA on a desktop alone an interpreter would be fast enough.

**Alternatives:** interpreter (mGBA); JIT (specialises at run time and never
faces the code/data separation problem); decomp port (per-game manual work;
decomps are ground truth for us, not a method).

**Costs:** code discovery is undecidable in general, so the interpreter
fallback is required; code copied into RAM breaks the "fixed program"
assumption; timing gets coarser.

**Would change our minds:** a real game spending most of its cycles in the
fallback interpreter.

**ESP32 is a stretch goal, not an initial goal.** The XIAO ESP32-C6 was never
june's pick (4 MB flash can't hold a 32 MB ROM). If it happens, likely an
ESP32-P4 or S3 with external storage.

## 2. Emit Rust source

**Decided:** emit Rust source (`quote!` + `prettyplease`), compiled with the
runtime by cargo. If Rust hits a wall, the next backend to try is LLVM IR
(`inkwell`; what that would look like and cost:
[research/llvm-backend.md](research/llvm-backend.md)). C is out: june wants
the portability rustc/LLVM gives (many hosts and targets from one
toolchain), and wasn't sure how far C would go there. Cranelift is out: no
32-bit RISC-V or Xtensa backend, weaker optimiser.

**Why:** the runtime is Rust, so the memory accessors inline into generated
code with no FFI or cross-language LTO; one toolchain for desktop and no_std;
rustc type-checks the output.

**Costs:** no `goto` and no guaranteed tail calls; compile time on huge
generated functions (rustc/LLVM are slow on huge functions and `match`es;
the output is split into modules and crates, and a clean build per game
over about 10 minutes is the point to worry). june's view: these are
problems to solve, not reasons to switch.

**Goto elimination has prior art** (relooper, stackifier, Ramsey's "Beyond
Relooper", decompiler structuring); see decision 8.

**Idea (june, 2026-10-24): a source map.** Generated code carries a map
from guest addresses to names for functions and variables. The decomps'
symbols fill it where they exist, and LLMs propose names for the rest.
Naming changes no behaviour, so it never costs exactness, which makes it
the cheapest route to readable output.

**Two builds of a ROM.** The play build (`gbaa-recompile`) is printed only
for exactness, build cost and speed, and never read. The native lift
(`gbaa-lift`, [native-port-design.md](native-port-design.md)) is the game as
a plain Rust program, and it is meant to be read and modded: names and
types from the decomps' maps, readable enough to edit directly.

- **The decomps are the oracle.** pret's pokeemerald (and pokeruby,
  pokefirered) give exact names for functions and variables, and their
  graphics and music as files, to score naming and asset extraction against.
- **No way back to the GBA.** Generated Rust runs on the emulated machine
  or as a native program, so it can't become a GBA ROM; mods run in gbaa
  only. Patching the ROM itself (the ROM-hack way) would be a separate
  tool, and isn't planned.
- **Legality:** generated code is the game's code translated, so it stays
  private, like the ROM. A source map holds only addresses and names.
- **Asset design:** [asset-extraction-design.md](asset-extraction-design.md)
  (why it watches rather than reads, what mid2agb needs to rebuild the
  ROM, overrides served at the load).

**Modded builds are plain Rust programs (june, 2026-10-31).** Save states,
rewind and readable mods can't all hold: a mod is ordinary Rust, ordinary
Rust can reach the world (a network request, a file, the clock), and
nothing that touches the world rewinds for free. No middle ground for now:
- **Unmodded builds keep everything:** save states, rewind, netplay
  rollback, mGBA states and the byte-for-byte checks, mostly native code
  and the nice UI. Real ROM addresses stay in their state (return
  addresses and function pointers both;
  docs/research/code-without-rom-addresses.md).
- **Modded builds get none of that.** No save states, no rewind, no
  rollback. They are fully native code using ordinary memory, not a
  GBA-sized memory block a developer has to work around: literally a Rust
  program. Anything they need of that kind they work out themselves.
- **How a game gets there** is [native-port-design.md](native-port-design.md):
  state in one typed `Game` struct, the hardware as a library, time only at
  waits, function pointers as IDs, holes as build errors, the play build as
  the oracle.
- **Settles the stack questions for mods:** no resumable mod functions, no
  replay-from-checkpoint, no held frame hand-off. The guest-RAM record that
  re-ran a lost mod call's block was unsound under rollback (a restored run
  called the callee one and a half times, a straight run once), is no
  longer needed, and is deleted.

**The mod view is retired (june, 2026-11-20;
d/may-mod-view-deleted-happens).** The native lift is what the mod view
(a readable form per function
beside the play build, and mod copies cut from it) was meant to be, so
modding a game means editing its lift. The mod view's modes are gone
from `gbaa-recompile` (#50), and its mods with them: Kirby's half-speed
port was dropped (june, 2026-12-31), as were Emerald's text-speed and
main-menu mods, to be redone on the lift. Source maps and names
carry over: the lift takes its names from them. The owner agreed to leave
seven of the mod view's features out of the lift (2026-11-19,
d/may-these-mod-view-features):

| The mod view | Why not for the lift |
|---|---|
| `insn!` markers, and assembly as text or comments (`--asm-text`, `--asm-comments`) | The lift is meant to read as a program, not a CPU. Each block's guest pc stays out of the text (`pcs.txt`, put back in check builds' copies for `runtime::guest_pc::set`: `native/lift-pc-markers`), and `just dis` gives the assembly at that pc |
| A readable form per function (`--readable LIST`) beside the play view | The lift is one form for every function |
| Timing macros (`tick!`, `call!` writing lr, `ret!`, `regs!`) | The lift has no cycle counting or guest call frames for them to stand for |
| Resumes inside a modded function (run in the interpreter, counted) | A lifted program never resumes at a guest pc: no save states mid-function, no `MAX_DEPTH` unwind |
| The naming loop for games with no decomp (agents name a sample, scored against pret, leak controls) | Unparked in a new form by decision 17. The owner had parked its gate ("june sees the naming score before it runs at scale", 2026-11: naming isn't ready). The loop writes a names file, and the lift reads names files as they are. Port it if she unparks it: the agent would see the lift's print of each function instead of the readable one |
| `just mod-find` (the functions that read or write a struct field) | The lift prints typed accesses as text, so `grep 'Ref::<t::Pen>::new(.*)\.x()'` over `out/<game>/src` lists them. A tool isn't needed until a game's lift is too big to grep |
| Snapshots of the readable print (`just snapshots`, `just snapshots-readable`) | They held a printer change against fixed Emerald prints in the private repo. The lift's equivalents are the C programs' lifts (public, rebuilt each check), their bars in `lift-check.toml`, and `just lift-metrics` |

The mod view's code is gone: the readable printer, its prelude, macros and
types, its text and DWARF comments, and the runtime's mod calls (#51).

**Trust pret's prototypes for two-form calls (june, 2026-11-27;
d/getmondata-narrow-calls).** Emerald's `GetMonData` has a two-argument
and a three-argument prototype; the third (r2) is read only for some
constant fields. The lift takes pret's two-argument prototype for those
calls rather than proving r2 unread per field or checking a declared form
by tests: Emerald is the focus, and we already trust pret. Cost: untested,
so a wrong prototype prints a call that drops a live argument.

## 3. Semantics written once, over a `Sem` trait, plus a small IR

**Decided:** each instruction's meaning is one function generic over a
tagless-final `Sem` trait. Decoded fields (registers, immediates, S bit) are
plain Rust values, so they are static by construction; only `S::V` is
dynamic, and no binding-time analysis is needed. Interpretations:

- `Sem<V = u32>`: the interpreter (monomorphised, zero-cost).
- `Sem<V = ValueId>`: builds a small per-block SSA IR (explicit flag values,
  loads/stores, control exits). Flag liveness (backward) and const-prop run
  on it; the IR is then printed to Rust. This replaces the original plan of
  `V = TokenStream`, which can't host backward analyses.
- `Sem<V = AbsVal>`: an abstract interpreter (value-set analysis) for
  discovery. **Required, not optional** (2026-10-19, from the jump-table
  research): jump-table recovery (5c) and the far-jump `bl` rule (5a) both
  run on it.

**Alternatives:** two hand-written copies (drift); a spec DSL generating both
(no ARMv4T Sail model, a language to maintain); IR-only (P-code/VEX style).

**Costs:** designing the IR; the trait needs effect operations (branches,
CPSR writes, `swi`, loads into `pc`), which is most of the design work.

**Would change our minds:** the IR becoming the real semantics with the trait
a mere builder (drop the trait, interpret the IR); the effect interface
tangling around `ldm`/`stm` and mode switches.

## 4. Decoder: `unarm` behind our own enum

**Decided:** use `unarm` (MIT, no_std + alloc, used by objdiff and the DS
decomp tooling) with `Options.version = V4T`, wrapped by an adapter (~300–450
lines) that maps its `Ins` into our own instruction enum, which `Sem`
consumes. Pin the version. june preferred off-the-shelf over hand-written.

**Evidence (research agent, 2026-10-18):**
- Sweeping all 2^28 ARM words (cond = AL) and all 65,536 Thumb halfwords with
  V4T: no v5+ instruction decodes; one v6K/v8 hint (`csdb`, E320F014) slips
  through and must be filtered.
- Quirks correct: ldm/stm base in list, mul rd==rm, ldm user-bank bit, msr
  field masks, shift-by-register, `ldr pc`, `movs pc, lr`.
- `yaxpeax-arm` ignores its ARMv4 setting (decodes clz, blx, ldrd, qadd, bkpt
  as valid) and has an untyped operand list: ruled out.

**The adapter must handle:**
- ~60 of unarm's 233 variants are reachable on v4T; fold aliases back
  (shifted `mov` → `Lsl`/`Lsr`/…, sp `ldr`/`str` → `Pop`/`Push`, Thumb
  variants reuse ARM ones with `thumb: true`); catch-all arm for v5/v6.
- A small raw-bits fallback for encodings unarm calls `Illegal` but the
  ARM7TDMI executes: nonzero "should be zero" bits (mul [15:12], bx [19:8],
  tst/teq/cmp/cmn with rd ≠ 0, 112 Thumb `bx` encodings) and empty register
  lists.
- unarm bug: msr immediate rotates by `rot` instead of `rot*2` (E328F20F gives
  0xC0000003, should be 0xF0000000) in `MsrOp2::parse`. Work around it and
  send the fix upstream.
- Thumb `bl` halves are decoded separately (a lone half is `Illegal` in unarm).

**Correction:** real typed ARM+Thumb decoders are 1,000–1,500 lines (mGBA
~1,490, rustboyadvance-ng ~1,089), not the 600–1,000 first claimed.

**Fallback:** hand-write ~1,100 lines, keeping unarm as a dev-dependency to
sweep-compare against. Choose it if unarm's 23k-line generated parser hurts
ESP32 build size or compile time.

**Would change our minds:** a steady trickle of unarm bugs in rare corners
(its README makes no correctness promises).

**Watch (2026-10-19, from building the adapter, #2):** two unarm bugs so far
(the msr rotate above, and `ldrh`/`strh`/`ldrsb`/`ldrsh [r0, rm]!` decoding as
`Illegal`), and unarm is stricter than the research found: it rejects many
encodings the ARM7TDMI executes (`mov` with rn ≠ 0, junk in `swp`/`mrs`/`msr`
should-be-zero bits, empty `msr` masks). The adapter rewrites each word into a
form unarm accepts before parsing (following mGBA) and checks against an
independent reference decoder over all 2^32 ARM words. Not enough yet to
switch, but it counts toward the trickle.

## 5. Code discovery

**Decided:**
- **5a.** Recursive descent from the ROM entry and branch/`bl` targets, not
  a linear sweep (literal pools sit between functions). Take inspiration from
  Ghidra, IDA and existing GBA disassemblers/decompilers (prior art exists;
  borrow heavily; see `research/discovery-prior-art.md`).
  **Far-jump `bl`:** agbcc and GCC use `bl` as a long jump (usually a switch's
  default case) inside big functions; treating it as a call gives wrong code.
  Rule: a `bl` is a jump if every return its target reaches leaves sp above
  its entry value (it pops the caller's frame). Computed as a fixpoint on
  `Sem<V = AbsVal>`. Measured 547/548 on agbcc Emerald and 721/732 on modern
  GCC, no false ones, and it needs no function extents. Also: GCC's `bl` to
  a local `bx rN` stub is an indirect call to rN, not a call to the stub.
  **LLVM (agb) additions** (2026-10-20, #25 and #30): rustc/LLVM uses `bl`
  as a long branch to cold panic blocks and inside a `main` that never
  returns, where no return exists for the rule to see. So a `bl` from a
  function with a `push {…, lr}` prologue into the span of its own reached
  code is a jump too, unless the target is itself a prologue or a `bx rN`
  stub (functions don't nest). The probe also answers "never returns"
  (no return at all, every jump resolved, none leaving), and nothing
  follows such a call. And a probe that reaches no return keeps an earlier
  "jump" unless what stopped it is such a call or data, which ends a
  flip-flop between cases that far-jump to each other.
- **5b.** ARM/Thumb mode tracked through `bx` targets resolved by const-prop;
  unresolved targets become dynamic exits through the dispatcher.
- **5c. Jump tables: value-set analysis** (`Sem<V = AbsVal>`) over the
  jump's backward slice, **no per-compiler matchers** (2026-10-19, june
  adopted `research/jump-tables.md`). Both approaches resolve 675/676 tables
  on agbcc Emerald; on a modern-GCC Emerald build, V gets 583/617, matchers
  580, the union 600; neither gave a wrong target. Matchers cost ~280 lines
  per compiler family and a second way to be wrong, and can be added behind V
  later without changing the design. Discovery rejects tables whose targets
  don't decode or leave the function. If modern-GCC games later spend time in
  unresolved switches, add backward refinement through the IR (Ghidra-style),
  which recovers most of V's misses.
- **5d.** ROM pointer scan for candidate entries, kept apart from code
  recursive descent confirmed. **Validation** (2026-10-19, from the discovery
  research): a candidate decodes cleanly to a return without running into a
  known literal pool or overlapping confirmed code. A `push {…, lr}` prologue
  only **ranks** candidates; requiring it would drop 414 address-taken
  Emerald functions, and only 61% of modern-GCC Thumb functions start with
  one (agbcc: 93%).
  **Plus one piece of evidence** (2026-10-20, from building discovery, #18):
  a validated candidate also needs a `push {…, lr}` prologue, code loading
  its address, or a known function pointer beside it in a table. Without
  that, text and battle scripts that decode as plausible code drop Emerald
  precision to ~0.89. Cost: a leaf function with none of the three is missed
  (the interpreter fallback and seed logging, decision 6, catch it).
  What else counts as "beside it in a table" (a struct table's pair, a
  column of records, a table whose base code loads, a task's late switch)
  grew one rule at a time as games' leaf handlers with no push went
  missing; the rules are in `analysis::discovery::scan`'s module doc, and
  each was kept only with no new false start against the decomps' ELFs.
- **Checking discovery:** precision and recall of function starts against
  the pokeemerald ELF, specified in `research/discovery-prior-art.md`
  ("The discovery-accuracy check"). Baseline to beat: 99.87% precision,
  93.49% recall (gbadisasm seeded by a pointer scan).

**Would change our minds:** runtime seed logging (6) finding nearly every
missing entry quickly makes the scan optional.

## 6. Profile-guided discovery

**Decided (june trusts Claude's call here):** when execution reaches an
address with no compiled function, the runtime runs the interpreter and logs
the address as a seed for the next recompile. The interpreter hands control
back to compiled code as soon as it reaches an address that has some. The
seeds come from play and can't be regenerated from the repo; a run writes
them to the file its `seeds_file` option names.

**Alternatives:** fail hard on unknown addresses (N64Recomp-style; needs
perfect discovery, usually from symbols); a JIT fallback (a second backend).

**Why:** discovery misses cost speed, not correctness, and shrink with each
play-and-recompile round.

**Costs:** the interpreter/compiled handoff must be exact (registers held in
Rust locals must be written back at every handoff); coverage depends on how
far someone plays.

**Would change our minds:** a game stuck in the interpreter in a hot loop it
never leaves; then add a bounded recompile-while-running mode.

## Prior art we will use

`gbadisasm` (github.com/camthesaxman/gbadisasm, used by pret; recursive descent, agbcc jump tables) is the first thing
the discovery research reads and borrows from, and the pret decomps' symbol
maps are ground truth for checking discovery (milestone 5).

## 7. Code copied into IWRAM

**Decided for agb ROMs (#54, sprint #56):** code a ROM
copies into IWRAM is recompiled where it runs, as overlays, one per block,
and runs compiled while IWRAM still holds the instruction bytes it was
compiled from. Copies are found from discovery's BIOS copies with constant
arguments and, failing that, by running the ROM at recompile time; blocks
the code patches are built once per version seen in that run. How:
`runtime::overlay`, `codegen::variants` and `codegen::seen`.

**Why:** this is where the fallback's time went. Over 600 frames (#54) the
fallback's share fell from 19.2% and 26.4% of guest time on the two agb
sound ROMs to 0.1%, with no overlay invalidated and the frames and
registers equal to the interpreter's (`just first-frame`). The lead from
the discovery research (copies are found statically from the copy call)
holds, so nothing hashes at run time.

**Alternatives:** keying overlays by a hash of the bytes, checked on every
entry (the proposal before #54; O(size) per entry); guarding the whole
copy (invalidated by every IRQ in agb); interpreting RAM code (decision 1
would lose a fifth of the agb sound ROM's time to it).

**Costs:** a bit test on every IWRAM store, stack pushes included; a flag
test before every overlay block. A store that rewrites a later instruction
of the block running is seen only at the next block. At most 4096
overlay blocks (a copy past that stays interpreted); a store to a watched
word scans the overlay table. The share compiled in RAM counts only the
cycles overlays tick, not a `swi` or DMA they start. Code that only
reaches RAM through a computed address (a function pointer loaded from
data) isn't entered, so it stays interpreted.

**Evidence:** the runtime's guard tests (`dispatch/tests.rs`: an overlay
runs; a store into its code sends it to the fallback; a store to a data
word between overlays doesn't; the old bytes make it valid again), and
`agb/iwram-rewrite`, an agb program that overwrites its own IWRAM function
at frame 20 and restores it at frame 40: interpreted and recompiled
frames and registers match, with one invalidation.

**The native lift** (native/lift-patched-iwram-loops) has no guards or
fallback: it lifts each copy once, from its ROM bytes. Its own run of the
same 1800 frames (`codegen::patches`) notes each instruction of a copy
that runs with other bytes, and the lift builds that instruction as every
version seen, the one IWRAM holds at that moment running (a load of the
word and a guarded version each, `func::patched_insn`); other bytes stop
the game, as a compiler's trap does. Per instruction rather than per
block, so a slot patched in the middle of its own function (RHH's m4a
mixer: the interpolation loop's templates) or by the caller of its
function (the sample decoder's stores) runs as patched, and the block's
control flow is never in question. A version that may leave its block (a
branch, a write of pc, a BIOS call, an `msr`) is a hard hole.
`agb/native-patched-loop` is its test (`--patches-ignored`, the old lift,
its planted control).

**Still open:** a copy made only after the recompile run's 1800 frames
with no input runs in the fallback, and so do versions of patched code
that run doesn't see. Copies into EWRAM (no ROM we have runs code there),
code run on the stack (agb_flash's `ReadFlash_Core`: its address moves
with the call depth; position-independent overlays would cover it), code
built at run time (no ROM bytes to compile), and RAM code reached only
through a computed address stay interpreted. jsmolka's `nes` copies its
code into VRAM, where no overlay goes, so it all runs in the fallback.

## 8. One Rust fn per guest function

**Decided (milestone 2, codegen #31, checked by first frame #32):** each
discovered function becomes one Rust fn, `fn(&mut Machine, key) -> Flow`.
A call to a known function (`bl`, `mov lr, pc; bx rN`) is a Rust call; a
`bl` to a `bx rN` stub (GCC's and LLVM's call-via-register) is an indirect
call through the table, `rt::call` (decision 7). Every resolved jump table
keeps a fallback arm to the dispatcher. Guest recursion is host recursion.

**Why:** the naive form (v1: a `loop { match pc }` over the function's
blocks, every block start a key in one sorted table the dispatcher
binary-searches) was the baseline later milestones measured against
(sprint #36). `loop { match }` handles irreducible flow for free.

**Alternatives:** one fn per block (every transfer through the dispatcher).

**Evidence:** 22,500 SingleStepTests cases through generated Rust match
the interpreter (`just sst-gen`); jsmolka's `arm`, `thumb`, `memory`, `nes`
(which runs in RAM, so in the fallback) and `bios` match it at their idle
loops (`just recompile-check`, #31); and june's first-frame ROM, `arm`,
`thumb` and the agb sprite example draw the identical frame
(`just first-frame`, #32).

**Structuring (decided 2026-10-24, `structured/design`; design in
`docs/structured-codegen-design.md`):** reducible functions get Ramsey's
dominator-tree translation into `loop`, labeled blocks, `if` and `match`;
each irreducible region stays v1's `loop { match pc }` as one collapsed
node; overlays and functions that fail the recompile-time structure check
stay v1. Every edge keeps v1's flag writes, cycles, tick and yield return;
nothing merges ticks, re-tests a condition or copies a block. The
structured body runs only from the function's entry: the dispatch table
holds only function entries, and a resume runs in the interpreter until
the next entry (june, 2026-10-24). To make resumes rare, calls settle at
the call site, IRQs and halts are taken inside the tick, and the guest runs
on its own stack, so the frame end pauses it instead of unwinding. The
alternative was a second, v1 body per function for resumes.

**Why:** the reviews (`docs/research/structured-control-flow.md`,
`static-recompilers.md`) find Ramsey's translation the only technique
that adds no code and no computation on reducible input, and 99.5–99.9%
of Emerald's and modern GCC's functions are reducible. No paper handles
our many entries; one body keeps the generated code from growing.

**Would change our minds:** the structured form making LLVM slower to
build than it makes frames faster; resumes staying common.

## 10. ABI trust: modular checking at open edges, inference inside

Keeping registers in Rust locals across calls needs per-function summaries
(reads, clobbers, preserves). june's framing, which we adopt: Hoare-style.
Give specs to the connectives and builtins (BIOS calls), check each function
against its spec, and whole-program soundness follows by composition.
Inference is "where the constraints get solved": bottom-up over the call
graph, which needs every caller in view.

So: infer summaries for functions whose callers are all known (direct `bl`
only). At open edges (address-taken functions, anything the interpreter can
call into, indirect-call targets) the spec is fixed to AAPCS and checked, not
inferred. Same shape as inferring private functions but requiring
annotations on exports. A function that fails its check stays in safe mode
(all registers in `cpu.r[]`).

Interrupts are only taken at sync points (decision 11), where everything is
written back, so they don't break this. Oracle: run safe and trusting builds
and diff register state.

**Would change our minds:** the diff oracle finding mismatches we can't
explain, or open edges being so common that inference buys nothing.

**Re-scoped (2026-10-24, `structured/design`, from
`docs/research/registers-and-types.md`):** registers in locals need no ABI
trust. Inside a function, guest registers and NZCV live in Rust locals,
written back at every point something outside the function can read the
CPU (calls, exits, `swi`, PSR and user-bank ops, every tick's yield path)
and reloaded after the ones that write; LLVM's SROA does the promotion.
That is the new "safe mode", and it is exact by construction. Summaries
then only shrink a direct call's write-back and reload sets (no push or
pop can be deleted: the stack is guest memory). If built: Van Emmerik's bottom-up
preservation analysis with `<all>` for unknown callees, checked as
`r_exit = r_entry` over all paths (rev.ng), a stack-slot restore trusted
only where value sets prove no store between can hit the slot, agbcc's
convention (r4–r10 and sp preserved) as the fixed spec at open edges, and
every failure staying in safe mode. Stack slots stay in memory and no type
recovery goes into codegen. In the play build, locals cost far more build
than they won and stay off behind `--locals` (june, 2026-10-26,
d/registers-rust-locals-cost-58; structured-codegen-design.md, step 9).
The native lift computes summaries (`codegen::saves`) for its own
function shapes.

## 11. Timing

**Decided (milestone 2, interpreter #27, codegen #31):** an estimated cycle
count, not cycle accuracy. The interpreter ticks per instruction; generated
code ticks at every block exit with the block's summed cost
(`armv4t::cycles::cost`, shared by both). How: `runtime::sched`.

**Wait states (emerald/wait-states, 2026-10-21):** counted as mGBA counts
them (`runtime::waits`). Not modelled: VRAM stalls in mode 2 and EWRAM's
wait control register. Without the waits Emerald ran about 2x fast and
skipped mGBA's lag frames; with them its intro reaches `Task_Scene1_Load`
at frame 204, as mGBA does.

**Time that hangs on values (emerald/intro-rayquaza, 2026-10-22):** also
as mGBA counts it: a failed condition costs 1S, a multiply's internal
cycles come from its operand, an `ldm`/`stm`'s accesses are sequential
after the first. Before, Emerald's sound mixer ran 6 lines a frame long
and the Kyogre scene's load missed a V-blank that mGBA makes.

Blocks are capped at 256 instructions to bound IRQ latency; there is no
mid-block sync after I/O stores.

**Why:** the GBA games we target sync on V-blank, not on exact cycles;
block-granular ticks keep the fast path an add and three compares.

**Costs:** IRQs land at slightly different instructions in the
interpreter and compiled code, so the checks compare final state (frames,
registers at an idle loop), not traces. An IRQ enabled by an I/O store is
taken at the end of its block.

**Would change our minds:** a ROM that needs IRQs within a few
instructions of the store that enables them (then split blocks after
constant I/O stores), or one whose behaviour depends on wait states.

**Play builds don't keep mGBA's timing (mod/no-timing-flag, june,
2026-10-30):** `gbaa-recompile --timing instant|static|exact`. A game's
build defaults to instant: every fetch as if the prefetch buffer always had
it, data accesses free, one cycle constant per block exit. exact stays for
the checks, which all pass `--timing exact`: mGBA is still the oracle. On
Kirby instant loses a few lag frames and shifts the RNG, nothing a real GBA
couldn't do; june can't tell it apart and finds it more responsive.
docs/research/mod-view-without-timing.md.

**The interpreter plays instant too (june, 2026-10-31):** `gbaa-desktop
--timing instant|exact|static`. A recompiled build's fallback and
`--interp` follow the build's own timing. Every check that runs
`gbaa-desktop` or a build passes `--timing exact`; `gbaa-interp`, a check
runner, stays exact unless told. Netplay's build ID holds both the code's
timing and the interpreter's, so peers on different timing are refused.

**Native timing, for the native port's check (native/timing-native,
2026-11-01; june's call, d/may-native-port-s-check):** `--timing native`
times the play build the way a native program does (native-port-design.md,
sections 3 and 7): code takes no time, and the clock moves only at the BIOS
waits, the copies' stalls, DMA, and idle loops (`armv4t::idle`). A read of
`VCOUNT`, `DISPSTAT` or a timer moves no time
(d/a-vcount-dispstat-or-timer-read-outside-a-poll). A loop that waits for
an interrupt through the functions it calls (Emerald's `DoMapLoadLoop`)
would hang, so past a budget of passes each pass of such a spin loop runs
the clock to the next event (june, d/busy-loop-calls-functions-let;
docs/research/busy-wait-loops.md; `runtime::sched`, `crates/runtime/spins.toml`
for loops the rule misses).

**Costs:** a loop that polls anything and stores, with no call and no
BIOS wait, hangs, no time passing in it, until it is listed in
`spins.toml`; the hole report only finds loops that call. An H-blank
handler runs at H-blank's start, and code after a wait it ends resumes
there. `route-check --timing native` serves `--same-states`; a unit's own
run still compares with mGBA's hashes, made at exact timing, so it fails
there. Netplay's timed resumes (`interp_block`) don't see idle or spin
edges.

## 12. BIOS

**Decided (milestone 2, #28):** high-level emulation in `runtime::bios`,
one entry (`bios::swi`) for the interpreter and generated code, integer-only
like the original. An unimplemented call faults with its number and
address. Calls take time as mGBA's HLE BIOS counts it; Emerald's copyright
screen depends on it: its 96 KB VRAM fill has to span a V-blank.

**Why:** no BIOS image to ship, and the calls are small and documented.

**Costs:** each call is ours to get right; GBATEK, mGBA's HLE and the
Cult-of-GBA BIOS are the references, and jsmolka's `bios.gba` the check.

## 13. Runtime

**Decided (milestone 2, #26, #29, #33, #34; sound #52):** `runtime` is `#![no_std]`
(`just check-nostd` builds it for `riscv32imac`), with the machine generic
over a `Platform` trait (`present` a frame, `keys`, `audio`;
`docs/sound-design.md`).
A generated crate picks its platform with one type alias. The desktop
backend was minifb; it is now SDL3 (the owner's SDL3 + egui decision:
window, renderer and gamepads; built from source with cmake and a C
compiler and linked statically, dlopening X11/Wayland, GL and udev), with
integer scaling, a keymap, and a headless mode that dumps PNGs and frame
hashes. The PPU draws a scanline at a time.

**june's position on scope:** how far the PPU goes is limited by how long
interest lasts. Every PPU feature would be lovely; landing on just june's
agb sound ROM and pokeemerald working would also be a fine outcome. So order
the PPU work by what the next target ROM needs, not by feature
completeness.

**Still open:** the ESP32 backend (stretch goal; `Machine::new` builds the
bus by value, which an ESP32 will need in place).

**Lua scripts (the owner's answers, 2026-10):** mGBA's API, sandboxed by
default (files only under the script's folder, nothing run outside the
game, sockets on loopback) with a remembered per-script full-access
switch; Ironmon's updater and randomizer launch need that switch.
Breakpoints and watchpoints run the frames in the interpreter while one
is set: exact, and compiled code pays nothing for them otherwise
(`docs/research/lua-scripting.md`).

**The desktop front end (the owner's answers, 2026-10-29, after
`docs/research/emulator-ux.md`):** keyboard X = A, Z = B, as mGBA (in the
menu X confirms, Z backs out). Escape opens the menu as well as F10, but
only while no pad is plugged in, since Steam's desktop layout sends Escape
for a pad's B. Pad face buttons follow the printed labels. No game library
of our own: fit into ES-DE and frontends like it, with save locations
settable by flags and fallbacks so switching launchers doesn't strand
saves. Resume on launch is off by default and the menu turns it on
(reversed 2026-10-30); since it will be trusted, it survives a crash, with
auto states every 1 to 5 seconds. No colour correction: the picture stays
as it is. Every menu action works on a pad alone. A native menu bar on
macOS and in KDE's global menu (`docs/research/native-menu-bar.md`).
Whether a state load also rolls back the battery save is open: the owner
wants options before choosing.

## 15. Test inputs (june's position; expand as we go)

Start with the existing GBA test suites (SingleStepTests ARM7TDMI, jsmolka
gba-tests, armwrestler), then an agb ROM, then june's ROMs, then go from
there. None of these are committed; link them from outside.

**june's ROMs:** Pokemon Emerald (matches the pokeemerald decomp: symbols as
ground truth once its hash is checked), Emerald Imperium and Emerald Rogue
(romhacks built on the decomp), WarioWare Mega Microgame$!, Super Mariomon,
moonbeam. All of these are targets.

## Bootstrap before the factory

The early work (crate skeleton, `Sem` trait and IR, unarm adapter, test
harness) wasn't factory-shaped. It was bootstrapped by hand, tracked as
GitHub issues (the `#N` numbers in this file) in the private
`junewunder/gbaa-private` repo, before the factory was scaffolded.

## 16. The factory (settled with june, 2026-10-20)

The milestone 2 sprint's proposals for the factory (unit size, oracle,
resources; their measured reasons are in `docs/factory.md`) were taken as
written, with three changes. **mGBA is the oracle:** a checkpoint's expected hash is what mGBA
draws, not one set by eye, so checks are mechanical where mGBA agrees.
**The goal is every GBA game**, from ROMs june supplies; Emerald is where
the factory ramps up, not the end. **Save states:** load mGBA's save states
into the runtime at a frame boundary (all guest state is in `Machine` there,
and the dispatcher resumes any `cpu.pc`), so a checkpoint deep in a game is
a state plus N frames, compared with mGBA from the same state. The spec is
`docs/factory.md`; machines and lanes are in `docs/machines.md`.

**The satisfied line (june, 2026-10-21).** "Every GBA game" is the far
line. Done for now is june playing the Emerald romhacks natively on a Steam
Deck, with a controller, in-game saves and save states, fast-forward and
rewind if possible, and no janky emulation-layer feel. `docs/factory.md`
(Goal) has it; the units are the "Playing on the Steam Deck" group, ending
at its gate.

### Named ROM array indices (2026-12-28)

The lift emits `RomTable` only when a read uses a named array. Its
`Index<u32>` implementation discards the high bits lost when ARM scales
the index. A cast to `usize` alone could panic on a valid guest access.
Keeping that arithmetic in one place leaves each read as `table[i]`.

The measured `lines_prelude` is 1535, raising its bar from 1524 for
the agbcc and GCC builds of c-bits, c-loops and c-switch, and the agbcc
build of c-list. The other programs keep their existing bars.

## 17. The lifter's back half is rebuilt on our own IR (june, 2026-12-31)

**Decided:** everything after the first reading of the machine code is
replaced: first values, then a program tree, then a plain printer. Kept: code
discovery, decoding, the names and types files, the runtime. Replaced:
`crates/codegen/src/native`, 76,000 lines of passes that each repair the
text of a literal lift.

**Why:** fixed rules over values alone halve Emerald's leftovers
([research/ir-loop.md](research/ir-loop.md)), and 98% of Emerald ran that way at
once with every playthrough case's verdict unchanged
([research/ir-real-build.md](research/ir-real-build.md)).

**How:**

- The prototype (`crates/ir-lab`, tag `prototype-new-lifter`) is rewritten,
  not merged.
- A function takes the new form only when its check against the ARM
  interpreter passes, and the solver's where that applies. The rest keep
  today's form until the last one moves. Then today's form is deleted.
  june, 2027-01-01: that a game moves is settled, as nobody uses gbaa yet.
  Emerald moved then. The next step on `main` is whole games with nothing in
  today's form, with no more builds that mix the two.
- **Types an LLM gives** are kept when two agents working apart agree, the
  code doesn't contradict them and behaviour doesn't change. What the code
  can't show is recorded as not known. A fixed rule never overrules one
  ([research/ir-unseen.md](research/ir-unseen.md)).
- **Names** come after types, about 40 neighbouring functions at a time, with
  "unknown" allowed. june reads a sample before a whole game is named
  ([research/naming-from-evidence.md](research/naming-from-evidence.md)). This
  unparks the naming loop of decision 2, in this form.
- **Names and types are data.** They live in files keyed by address, and the
  code is generated from them. Nobody edits generated code to make it nicer,
  so better rules and better names never fight.
- **The first game without a decompilation is Kirby: Nightmare in Dream
  Land,** aimed at pret's quality. A public decompilation of it exists
  (`overjt/knidl`, no licence): it is for scoring at the end only, and nobody
  working on Kirby reads it. Metroid stays held out.
- **The mod layer waits** and is designed against the new code.
  june, 2027-01-02: today's way of making mods (`--cut`, `--replace` and what
  rests on them) may stop working until that design is built, so it doesn't
  hold up deleting the old lifter. The mod files stay, and the tag has the
  code that builds them.

**Costs:** two lifters until the switch. That is the state this repo has been
stuck in before, so the old one may only shrink
(`docs/budgets.toml` holds its limit), and the switch and the
deletion are issues of their own from the start.

**Would change our minds:** functions that never pass the check in numbers
that keep today's form alive for good.

**One product at a time.** june: gbaa has been a ship of Theseus, several
products in one repo with every old one still aboard. So replacing means
deleting, in the same change or in an issue that is already open. The tag
`before-new-lifter-2026-12-31` holds everything as it was.
