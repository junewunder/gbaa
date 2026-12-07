# The native port: a game as a plain Rust program

Why a native port is shaped the way it is, what was measured on the way,
and the design still to build. Decision 2 ("Modded builds are plain Rust
programs") sets the goal: a modded build is literally a Rust program, with
no registers, no GBA memory block, no CPU, and nothing kept for save
states, rewind or rollback. How the lifter works is in the code
(`crates/codegen/src/native.rs`'s module doc maps it; the hardware library
is `runtime::hw` and `runtime::video`; the check is
`crates/route-check/src/native.rs`), the timing it is checked at is
decision 11's "Native timing", and how stage B's pieces are checked is
[native-stage-b.md](native-stage-b.md).

## 1. Where game state lives

**One struct, `Game`, passed to every function as `g: &mut Game`.**
Rust's `static mut` needs `unsafe` at every access (and the 2024
edition's `static_mut_refs` lint refuses references to them), and statics
make two instances in one process impossible (two consoles for link
play, tests that run a function from a chosen state). A struct passed by
`&mut` is ordinary Rust, safe, and testable function by function.

**`#[repr(C)]` and plain-old-data, on purpose.** Games treat their state
as bytes: Emerald checksums and writes its save blocks a sector at a
time, copies structs with `CpuSet`, clears them with `memset`. Every
struct derives `zerocopy`'s `FromBytes`/`IntoBytes`, so `as_bytes()` is
safe and those routines keep working (and a native Emerald reads real
`.sav` files). That is ordinary Rust memory with a C layout, not the
GBA's map: no 0x0200_0000, no I/O or VRAM in it, and globals in any order
the lifter chooses.

### Pointers into state

A C pointer becomes one of three things, chosen per variable or field
from the points-to facts the lifter gathers:

1. **`&mut T` / `&T`, for a parameter that doesn't escape** (stored nowhere,
   not returned) and whose callee touches no other path to the same
   object. `GetBagItemQuantity(quantity: &u16)`. Needs a borrow proof
   per call site: the argument is a field path and the callee's effects
   (its summary's globals read and written) don't include that path's
   root. Where the proof fails, form 2.
2. **An index, where every value it can hold points into one array.**
   `struct Sprite *` that is always `&gSprites[i]` becomes `SpriteId(u8)`
   with `g.gSprites[id]`. The prettiest form, and the common one: task
   IDs and sprite IDs are already indices in pret's C.
3. **`Ref<T>`, otherwise**: a `#[repr(transparent)] struct Ref<T>(u32)`,
   the offset of a `T` inside `Ram`, resolved by a bounds- and
   alignment-checked `zerocopy` view of `g.ram`'s bytes. It keeps the
   pointer's 4-byte size, so structs keep their layout. It is a typed
   handle, not an address: its value has no meaning outside this
   program's `Ram`.

## 2. The hardware as a library

The GBA's devices are a library both builds share, built from the
runtime's own code, so that both builds draw with one renderer and mix
with one mixer and the oracle sees only the game's differences, never two
PPUs'.

**Prior art.** The PC ports of Super Mario 64 (`sm64-port`, `sm64ex`) and
Ocarina of Time (Ship of Harkinian, on `libultraship`) compile the
decomps' C for a PC and keep the game's interface to the hardware: the
game still builds N64 display lists with the `gSP*`/`gDP*` macros, and a
renderer (`gfx_pc.c`, "Fast3D") consumes those lists and draws them with
OpenGL or Direct3D; the audio microcode the RSP ran is reimplemented in C
(SM64's `mixer.c`). They didn't rewrite the game to the PC's model; they
replaced the consumer of the game's commands. For the GBA the "commands"
are register writes and the three memories, so our library keeps exactly
those, and its consumer is the PPU we already have. Higher-level
replacements (sprites as quads, widescreen, 60 fps tweens) are what those
ports grew afterwards, from that base, and are mods here too.

## 3. The frame loop, and interrupt handlers as callbacks

**The default keeps the game's own control flow.** `AgbMain`'s loop
stays a `loop`, and its wait is a call (`hw::wait_vblank(g)`). That call
is the frame end: it finishes the frame's lines, runs the V-blank
handler, presents, hands the audio over and polls the keys, then returns.
It works wherever the game waits: in `AgbMain`, or deep in a fade loop
four calls down, which older games do and which an inverted `fn frame()`
couldn't express. It is also the ordinary shape of a native game with
vsync in `present`. A host that must own the loop (a browser, an ESP32
task) runs `AgbMain` on a thread or a stackful coroutine, as the desktop
already runs the guest (`crates/desktop/src/coro.rs`).

**Inversion where it applies.** Where every wait is in the outermost loop
body of `AgbMain` (Emerald's: `ReadKeys`, the two callbacks,
`WaitForVBlank`, once a frame), the lifter can also print `impl Game {
pub fn frame(&mut self) }` with that body and a `main` that calls it,
which is what the SM64 port did by hand (`game_loop_one_iteration`).
Prettier, optional, and checked the same way.

**No nesting.** Handlers run to completion at the waits, idle edges and
library copies that move time, never inside another handler or inside
game code. A real GBA can take the V-blank IRQ while the main loop is
still mid-frame (a lag frame) or nest a V-count IRQ inside an H-blank
one; the native program can't. That is the one deliberate behavioural
difference, and why the oracle needs a play build that times the same
way (section 7).

## 4. Function pointers

The games use code addresses as values
([research/code-without-rom-addresses.md](research/code-without-rom-addresses.md)):
Emerald compares `gMain.callback2 == CB2_Overworld` and finds tasks by
their function; it splits a function into halves in task data
(`SetTaskFuncWithFollowupFunc`: `data[14] = (u32)func >> 16; data[15] =
(u32)func`, joined back with `(data[14] << 16) | data[15]`); Kirby picks
behaviour by comparing state-function pointers. Rust `fn` values can be
called but not reliably compared (identical functions may be merged, and
one function may have several addresses across codegen units), and they
can't be split into halves.

**So a function pointer is an ID: `FnRef`**, a `#[repr(transparent)]`
`u32` newtype (the pointer's size, so layouts hold), indexing one
generated table.

- **Untyped where they meet arithmetic.** The ID is a small integer, so
  the halves still work: `>> 16` gives 0, `& 0xffff` the ID, and the join
  gives the ID back. The lifter checks that the only arithmetic done on a
  value that holds an `FnRef` is that split and join (and `| 1`, the Thumb
  bit, folded at lift into the ID), via the value sets of everything
  flowing from a function constant; anything else (`<`, adding an offset,
  hashing) is a hole.
- **Tables of functions in ROM** (a battle script's command table, a
  state machine's handlers) are `static TABLE: [fn(&mut Game); N]` and
  called by index where the table is read only by index; one that is also
  read as words (copied into RAM, compared) is a `[FnRef; N]`.
- **An indirect call resolves statically** to "one of the functions in
  `FNS`": every address-taken function is an entry, so a call through a
  pointer is never a hole by itself. It is a hole when the value may be
  something that isn't a function entry: an address mid-function, in RAM,
  or computed.

## 5. Return addresses and registers

**Return addresses** vanish with calls: a call is a call. What remains is
code that uses its return address as data, which the lifter must turn
into control flow at lift time:

- **WarioWare's helpers** (code-without-rom-addresses.md, "Do the games
  read their return addresses?"): a `bleq 0x3000468` whose helper does
  `sub lr, lr, #24` and returns there, 24 bytes back into the caller's
  loop. The value analysis sees lr enter the helper as a constant (the
  call site's return, `0x3000448`), so the `bx lr` target is a constant
  too (`0x3000430`): the helper "returns" to one fixed block. The `bl` is
  then a jump into the helper's blocks, inlined into the caller's CFG,
  and the `bx lr` a jump to that fixed block, which structuring sees as an
  ordinary loop. Where the helper has several call sites, each gets its
  own inlined copy; where the computed return isn't one constant per site,
  it's a hole.
- **`__gnu_thumb1_case_uqi`/`_sqi`/`_uhi`/`_shi`/`_si`** (libgcc's switch
  helpers, which read a table at their return address and return past it)
  are already an indirect jump at the `bl` with a resolved target set;
  the native port prints a `match`, and the helper itself isn't emitted.

**Registers.** Between functions, registers become parameters and return
values, which needs per-function summaries (`codegen::saves::summarize`,
after Van Emmerik's preservation analysis; registers-and-types.md). On
Emerald (`native/summaries`, 2026-11-01) the summaries agree with pret's
prototypes for 13,359 of 15,158 functions, and every disagreement traced
by hand comes from something the binary really does or the analysis
can't see:

- **pret's alias.** 504 callers of `GetMonData`/`GetBoxMonData` with two
  arguments: pret's `GetBoxMonData2` is an alias of the three-parameter
  `GetBoxMonData3`, which reads r2 (`data`) for some fields, so a
  two-argument caller passes whatever r2 holds, its own entry r2 where
  nothing wrote it. The binary really reads it; the prototype is the
  alias's.
- **Indirect calls taken to read r0–r3** (656). `CallCallbacks` calls
  `gMain.callback1()` with r1–r3 unset, so they become parameters. All
  go away trusting indirect calls to read nothing, which is what C does
  but nothing proves. 619 more callers are derived from these two
  causes.
- **`ply_xwait`** (m4a.c): agbcc builds a word from bytes by masking them
  into an uninitialised local, `ands r2, r0` on entry r2. The binary
  reads garbage; so does the C.
- **A VLA.** `TryGetRandomWildMonIndexByType` moves sp by a run-time
  amount, so the return address's slot is lost and its `bx r1` is a jump
  to an unknown place.
- **Path-insensitivity.** `TryWriteSector` reads r2 after a loop the run
  doesn't know runs at least once.

With callee sets from the function-address flow
(`native/indirect-call-args-emerald`, 2026-11-19), complete sets take 55
of the 656 indirect-call disagreements off. The 601 left are all through
incomplete sets: callbacks stored through RAM globals and fields
(`gMain.callback1`, `gTasks[].func`), whose set is the one shared by
every `SetMainCallback`/`CreateTask` caller (thousands of functions), and
ROM reads cut short or too wide. Sharper sets need one set per field
rather than the shared one, and ROM reads made whole: both flow-precision
work.

## 6. Holes

There is no interpreter to run what the lift doesn't cover, so every gap
is found at build time (`analysis::holes`, `gbaa-holes`).

**Two strengths of hole.** A *hard* hole means no program can be printed
for that function: the build fails and names it, unless the holes file
gives a stand-in (a Rust file whose function replaces it, written by hand
or by an agent). A *soft* hole means the program is static and correct
but less pretty than the design wants: a region still bytes, a pointer
still a `Ref<u8>`, a ROM pointer read at run time, a function table still
`FnRef`s. Soft holes are counted, never fatal; they are the measure of
how far a port is from finished.

**Stages.** A: no hard holes; registers, CPU, stack and timing gone; RAM
as byte regions; I/O through `Hw`. Any game whose code is fully covered
can reach A without a decomp. B: state typed (from DWARF, or recovered),
pointers as indices or `Ref<T>`, ROM data typed. C: the pretty forms
(`&mut` parameters, `Box`, `fn` tables, inverted frame loop). Each stage
is checked against the same oracle.

## 7. The oracle

The native program draws the same frames as the play build from the
same inputs, and holds the same RAM; the play build is itself checked
against mGBA, so a native port inherits mGBA as its oracle through it.
The play build it compares with runs at `--timing native` (decision 11),
which times the way the native program does.

The alternative, the play build at `--timing exact` compared by game
frame (the Nth picture after the Nth return from a wait, RAM only at
frames where neither side lagged, timer reads replayed), was rejected:
it loses at the first lag frame or mid-frame interrupt, and Emerald's
intro already depends on one (decision 12: its VRAM fill spans a
V-blank).

## What exact code costs: the readable spike and Emerald's ten

Before the native port, the retired mod view's spike (`mod/decomp-spike`,
2026-10-27) wrote eight Emerald functions by hand as the closest Rust
that stays exact on the emulated machine. Every C statement had its line,
but each body was about 3 times pret's length (173 lines against pret's
55) and a fifth of the play view's (842), and 64% of its lines were the
machine: register sync blocks at exits and ticks, literal-pool loads,
frame push and pop, ticks and reloads after calls. Decompilers drop the
syncs by trusting the calling convention (Hex-Rays, Ghidra, rev.ng);
keeping exactness instead needs an interprocedural proof that every
return site writes them before it reads them. That machine share is what
the native port removes.

The same functions lifted to stage B by hand (`native/emerald-ten`,
2026-11-01; the code is private, in `mods/emerald/native-ten/`) take 34
lines for the eight, every global, field, parameter and enumerator with
pret's name. What's lost is pret's macros (`ISO_RANDOMIZE1`,
`NUM_TASKS`, `FALSE`), which DWARF doesn't carry.

## LLM rewrites that add helpers and change signatures

An LLM pass should be able to name a repeated inlined shape as one Rust
item (Mirror's task struct lookup, 1,070 times in the lift) and to change
a signature. Tests, not proof, as for rewrites. Both additions are lifter
inputs, not edits of lifted text, so they reach every place the lifter
prints, and the next lift keeps them. The owner's answers:
`d/shared-helpers-the-lifter-makes-them-an-llm` (2026-11-27) and
`d/llm-signatures` (2026-11-28).

**Today.** A stand-in (`[[standin]]`) is the text of one `f_<key>` in
stage A's four-register form. Its callers are lifted code printed from
shapes, and a stand-in keeps four registers (`shape.rs`,
`Node::standin`), so a rewrite can't drop a parameter, return a typed
value or change a caller. A second item in its text is private to it, and
no lifted code calls it. A cut (`[[cut]]`) keeps the lifted signature,
and its calls print in its lift's shapes. fn-check enters both sides
through one four-register wrapper and compares what callers read. So it
is one function in, one out, in the same shape. (Before
`native/lift-proto-overrides`; a stand-in may now take its prototype's
shape, below.)

**Shared helpers.**

- *Finding them.* The clone count (`codegen::native::clones`) lists the
  repeated pure regions by occurrences × size.
- *Made by the lifter, named by an LLM.* Every repeat past a size and
  count bar prints once as a helper named by its shape (`h_<hash>`), with
  a call at every exact match and no LLM step (`readable/lift-helper-auto`;
  the bar is lift-check.toml's `[generated_helpers]`: ops, sites and
  functions, a load's rotate not counted; conditions excluded, as their
  compares print plainer). A region nested in one taken isn't made too.
  An LLM's `[[helper]]` entry then names one and may give it a body
  (`native/lift-helper-match`). In `mods/<game>/helpers.toml` (private;
  a test program's `helpers/<name>.toml`, passed by `just lift` and
  lift-check as `gbaa-lift --helpers`), a `[[helper]]` gives `name`,
  `like` (one site's first instruction), `params`, `returns`, `kind` and
  `why`, and `ops` where regions of one signature start at one site. The
  lifter takes that site's normal form as the pattern
  (`codegen::native::helpers`), so the LLM writes no pattern language and
  can't write one that differs from the code. The normal form is the IR's
  own ops, each a `let` as the lift prints an op, on inputs numbered in
  the order the region first reads them, with the IR's several spellings
  of one shape folded exactly (an add of a constant, a chain of them, a
  subtract, a commutative op's constant on its right). It prints a call at
  every exact match, a later match on the same inputs with no store
  between reusing the first call, and the report lists the calls and the
  near misses (alike but for constants, by the constants that differ). By
  default the helper's body is the pattern itself, printed once in
  `helpers.rs`, which is exact by construction. An optional `body` written
  by the LLM is tested (below). Built so far for expression trees (pure
  ops and loads with no store before the value), `kind = "fn"`; a
  diamond's site is refused, as below, and so is `kind = "macro"`.
  The name and the choice are read against the names files and the
  source (`TaskGetStructPtr` is a katam macro, with no symbol). No rule
  tells a concept the authors had from a compiler idiom or chance.
  Stand-ins name a helper as they name lift items.
- *Function or macro.* A helper is a function (values in, a value out,
  `g` and `Result<_, Exit>` allowed) unless its region leaves the enclosing
  function or loop, assigns caller locals that live on, or takes a place.
  Then it is a macro, and the lifter refuses `kind = "fn"`, naming why.

**Signatures** (`native/lift-proto-overrides`, built). Callers print from the
callee's shape, and a names-file prototype sets that shape, refused only
on a proven read. A changed signature is a prototype in
`mods/<game>/protos.toml` (a test program's `protos/<name>.toml`, passed
by `just lift` and lift-check as `gbaa-lift --protos`; `[[proto]] fn,
proto, why`, `fn` a name or a key; `codegen::native::protos`), written by the
LLM and winning over the names files (and their other forms). The next lift prints every direct
caller in the new shape, and pointer calls keep the adapter (`a_`). A
refused override fails the lift as a hard hole naming the read, because someone asked
for that shape. Only the registers count: an override dropping a
parameter the function never uses (c-chain's `frame(void)`: its count
goes into a field nothing reads) is taken. A `[[standin]]` with `proto = true` prints in that shape
(its callers call it so; `FNS` and pointer calls take an adapter printed
beside it), refused only where a caller is proven to read a register
after it that the prototype doesn't return, since its code is its own;
and only then can a rewrite drop parameters. A hand-written caller using
the old shape by name fails at rustc and is fixed at the call. Under
fn-check a checked stand-in keeps the four-register wrapper, which
enters the reference as the lift prints it and the stand-in in its
prototype's shape behind an adapter (`new_f_` to `new_s_f_`;
holes/fn-check/c-chain-agbcc-overlaps.toml). The planted control:
`gbaa-lift --plant-protos=FILE` takes a protos file unchecked
(lift-check's c-jump-agbcc, `protos/plant-c-jump-guarded.toml`: guarded
taken to return nothing), which the native check must catch.

**The checks.**

- *A helper with the pattern as its body:* exact if the matcher is right.
  lift-check tests the matcher: a C program with one macro inlined at many
  sites and a near miss (c/macro: five calls and one near miss in each
  compiler's build; agbcc's declared `item_of`, gcc's generated), and a planted wrong derived body that the native
  check must catch (`gbaa-lift --plant-helper`, its planted flag).
- *A helper with the LLM's body* (`native/fn-check-helper`; a
  `[[helper]]`'s `body`): `gbaa-lift --fn-check-helper NAME` runs the
  pattern's expansion (`ref_h_<name>`) and the body from the same state
  at each call on the run, with variants of the inputs and the RAM
  loaded, comparing values and state. The route covers the sites it
  reaches.
- *An override:* the function's own fn-check, the wrapper entering each
  side in its own shape. It doesn't see the callers; the native route and
  a planted wrong override on a C program do.
- *Nothing catches* code that no run reaches (Mirror's link code and pause
  menu, Emerald off its route), the structured inputs that random variants
  miss (round two's off-by-four, `docs/research/llm-pilot.md`), or a field
  value no run passes. Only exactness covers unreached code. So the design
  prefers derived bodies, exact matches and proven forms where they are
  cheap, and the report counts the sites that some check ran.

**Mirror's task struct lookups** (`native/lift-task-struct`) are the first
helper an LLM pass names, from the clone list, once the matcher and the
generated helpers exist; checked by the count falling, lift-check and
Mirror's route.
