# Stage B of the native lifter: how its pieces are checked

Stage B (2026-11-01 on): the native lifter (`gbaa-lift`,
[native-port-design.md](native-port-design.md)) turned from a literal lift
over byte RAM into typed functions, data and pointers. The units are in the
tracker's `native` group; how each piece works is the module doc of the
code it names (`codegen::native::*`), and current values are `just
lift-metrics`' table (bars in `crates/codegen/lift-check.toml`). This file
keeps the rule every lifter unit is checked by, why the library
recognition piece is parked, and the gaps the done pieces left open.

## How every piece is checked

1. **The native check stays green.** `just lift-check`: the programs of
   `crates/codegen/lift-check.toml` (and each program a unit adds) pass
   `route-check --native` against the `--timing native` play build for
   600 frames; the planted wrong store and the planted hard hole are
   still caught; each program lifted at the packed layout draws the same.
2. **A number moves, and a bars file holds it.** `gbaa-lift` writes its
   metrics (`metrics.toml` beside `report.txt`; the names and what each
   counts are `crates/codegen/src/native/metrics.rs`) and `--bars FILE`
   fails the lift when any metric is over its bar. The bars are maxima in
   `lift-check.toml`; a relation ("no four-register function without a
   summary hole") is a metric of its own with bar 0. A unit's check names
   the bar it lowers and to what; a fraction ("a quarter") is of the bar's
   value when the unit is claimed, since earlier units move the baseline.
   Bars and target counts measure precision, not whether the lift is right:
   the native check, `hard_holes` and planted controls never loosen without
   june. A unit may itself raise another bar (evidence: bar, both values,
   cause), or land on a direct measure when its target doesn't move (it
   becomes a bar; a named unit takes the target; the checker agrees). Then
   `just tracker decide --for-run`. No direct measure: ask june.
3. **The old behaviour is a planted control** wherever the stack is
   involved or the change could pass by not running: the native check
   skips the guest stack, so a wrong stack slot only shows where it reaches
   RAM or the picture. Each such unit keeps the old behaviour behind a flag
   (`planted_flags` in `lift-check.toml`) and shows that `lift-check`
   fails with it.

Each new behaviour gets a small agb or C program of ours (source in `agb/`
or `c/`, `global_asm!` for the machine-level case; its module doc says what
it tests and what the old lift gets wrong) added to `lift-check`.

## Recognising the agb library: parked

**Parked (june, 2026-11-01).** gbaa's target is games, and agb programs
are only our test inputs, so making their lifts small doesn't move the
project. The four units in this piece are parked, and RAM globals no longer
wait on them. If a real game needs library recognition (Metroid's sound
engine, say), file a unit for that game.

Of the spike's 111 lifted functions, two are the program's. The rest are
agb 0.25, `core`, `alloc`, `compiler_builtins`, `portable_atomic` and
`qrcodegen`, the same bytes in every agb program but for addresses.

The four, each card holding its check and bar: **library functions
recognised by code bytes** (`native/lib-signatures`; leave-one-out over
our agb builds, the agbcc games as the false-positive control), **the
four stand-ins written from recognised names** (`native/lib-standins`),
**library leaves as native code** (`native/lib-leaves`; the panic path,
`mem*` and division helpers; bar: the spike under 20,000 lines) and
**agb's runtime as hardware-library calls** (`native/lib-agb-runtime`;
bar: the spike under 8,000 lines).

Calls replace agb with hand-written Rust over `Hw`, never with the real
agb crate: agb targets the GBA (memory-mapped I/O, `asm!`) and doesn't
build for the host.

## Not filed

For stage C or later: the functions whose callee-saves aren't proven
(soft: each function keeps its own r4-r11), and replacing agb's allocator.
Also not filed: discovery's own fix for the gaps the lifter decodes (a
`bl`'s second half taken for a pool, a scan stopped short; `gap_targets`);
file it if a game needs it.

## Known gaps

What the done pieces left open, for the units that come next.

- **Falls and calls into an entry.** A call that returns into
  another function's entry passes the callee's r0-r3 and the caller's
  other registers and flags as before the call (a callee that changes
  flags the entry reads is lifted wrong). `agb/native-entry-jump` checks
  it and a `b` into an entry. The summaries don't count r4-r11 or flags
  a fall passes on as parameters, so `x_` stays whole for fall targets. A
  stand-in, and a jump through a register to a target no table names
  (`call_fn`), are still entered by the plain entry.
- **A store to `IME` the recompiler can't fold** (through a register a
  loop sets) still ticks at its block's end, not at the store.
- **Shapes return too much.** Results are what callers read,
  past a caller's hole what its path still holds (native/lift-returns-past-holes),
  but a caller in another code context or cut short reads all four, and an
  unknown jump by value gives every pointer's function its callers' reads
  but a proving jumper's or a forwarding stand-in's (Metroid's: r0 only).
- **The pile** (function addresses, `native::fnref`). Most words aren't
  proven and nearly every `call_fn` set is every address-taken function. No
  one kind of read holds them (`research/fnref-held-words.md`). RAM
  pointers (`GBAA_FNREF_RAM`), the heap by allocation site
  (`GBAA_FNREF_HEAP`, `native/fnref-heap-sites`) and registers a callee
  doesn't read (`native/fnref-live-registers`) are on by default since
  2026-11-21 (each `=0` turns its piece off). Call-site context and frame
  pointers (`native/fnref-context`, `native/fnref-frame-pointers`) are
  parked: about 8x slower than main's flow on Emerald, with their gains on
  agb programs. While sets stay this wide, `call_fn_four_complete`'s bar is
  the values measured, not 0.
- **Function-address flow, smaller gaps.** Proofs are per origin; a pool
  load folded from a non-pc-relative address gets a code-constant origin
  (dense IDs need per-site constant rewriting); "never read" words stay ROM
  keys. The widening moves each word's first reason with the code. A load
  bounded from ROM to outside it, or unbounded, reads no ROM (the closed
  world); a ROM-bounded read over 256 KB reads nothing (flagged); a
  `CpuSet` out of RAM copies its cells' and the pile's words to the pile,
  not to the destination's cells (`native/fnref-bios-ram-copies`); `ror` by
  an unknown keeps a form. A read "from here on" stops at the next object
  (a ROM data address a ROM word holds), assuming no index runs past one
  (`native/fnref-rom-read-bound`). Past 48M tokens it stops, proving
  nothing (`native/whole-lift-memory`).
- **Escape analysis** (`native::frame`). An escaping address marks only the
  slots at and above it; walking down too would leave about three times
  the accesses in memory, so it stays open and `--shadow-locals` checks
  it at run time. A callee's stack-argument bytes count only its exact
  sp-relative reads, and an indirect call is assumed to call the function
  that reads most above its entry sp, which callee sets would narrow.
- **Typed RAM** (`native::globals`). Without a names file, accesses that
  only touch are separate globals (the agb programs' globals are all
  `d_<address>` scalars); ranges aren't weighed against each other when
  carving. Most computed accesses (`load_computed_unknown`) have no value
  set at all: parameters from callers the analysis can't see and the heap's
  pointers. Pointers are guest addresses in both layouts (a `Ref<T>` too:
  its value is the guest's address), and the packed prelude's
  `ld16`/`st32` go a byte at a time (a word may span two globals).
- **Heap types** (`native::heap`). The run isn't sound for memory: a store
  through an address it can't place isn't followed, and the unknown part
  of an address doesn't stop it being typed. The type changes no bytes
  read (the field is at the access's address), so what `Game::at` checks
  at run time is all a wrong type can break: a non-RAM pointer in the
  unknown part stops the program. The allocator stays lifted: its free list
  holds pointers the run can't follow, so replacing it waits on frame
  escapes narrowing.
