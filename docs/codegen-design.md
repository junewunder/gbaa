# Codegen: the play build's design choices

Why `codegen` turns a ROM into the Rust crate it does, and the
deviations it accepts. How it works is in the code: `crates/codegen/src/lib.rs`
lists the modules (`func` for a function's blocks, `lower` and `print`
for IR to Rust, `emit` for the crate's files), `runtime::dispatch` the
dispatcher and its interpreter fallback, and decisions 8 and 11 the
calls, unwinding and timing. The structured form that replaced
`loop { match }` for most functions is
[structured-codegen-design.md](structured-codegen-design.md).

## The one invariant

**All guest state lives in `Machine` at every block boundary.** Registers in
`cpu.r[]`, flags in the CPSR, memory on the bus. A generated Rust frame
holds nothing but `pc`, the guest address it is about to run. So:

- any host frame of function F may run any block of F, and it doesn't
  matter which frame does it;
- unwinding any number of host frames back to the dispatcher is always
  correct, only slower (the frames' callers are later re-entered at their
  return sites through the dispatcher);
- the interpreter can take over at any block boundary, and hand back at
  any block start.

Every choice below leans on this. It is the part ABI-trust mode (decision
10) has to rework, by writing locals back at each of the same boundaries.

## Choices, and why

- **Return-like exits always return.** A dynamic exit whose target can't
  be a block of this function (a return, an unresolved jump, an exception
  return) returns rather than `continue`: under recursion a return lands
  on the same function's return site, and continuing there would run the
  outer call's code on the inner call's host frame, growing the host
  stack with every call rather than with guest depth.
- **`insn!` is a macro, not a comment.** `quote!` can't carry comments and
  `prettyplease` would drop them, so the generated crate defines
  `macro_rules! insn { ($($t:tt)*) => {} }`: it survives formatting, reads
  like a comment, and costs nothing.
- **`Flow` stays an enum with one variant.** It is the type every
  generated fn returns, and a later variant (a stop request, ABI-trust
  write back) shouldn't mean regenerating every signature by hand.
- **A generated `main`, not `gbaa-desktop --recompiled`.** The desktop
  binary can't load a Rust crate at run time without a dylib ABI; the
  generated binary links `desktop` as a library and has its CLI, plus
  `--interp` to ignore the table. So one binary runs both sides of the
  interpreter-vs-recompiled check.
- **Fallback seeds stay out of git** (`out/<name>/seeds.txt`). Decision 6
  says seeds are committed per game, but a seed file is close to a symbol
  map, so it stays out until the owner says otherwise.
- **Scanned functions (decision 5d) are compiled like confirmed ones:** a
  false one costs code size, never correctness, since it only runs if
  execution reaches it.

## Known deviations

- **ARM jump targets with low bits set.** In ARM state the interpreter
  keeps a jump target's low bits (`mov pc, r0` with `r0 & 3 != 0`,
  following NanoBoyAdvance). Exits that can do that go through
  `Cpu::apply_exit`, so `cpu.pc` keeps them; only the key is aligned. When
  such a key goes back through the dispatcher, `set_pc` writes the aligned
  address. No compiler emits that.
- **Open bus.** Open-bus reads depend on the prefetched instruction, so
  they need `cpu.pc`, which compiled code doesn't keep current. The
  interpreter stays the reference for `memory.gba`; if a game relies on
  open bus, generated code can store `cpu.pc` before loads from unknown
  addresses.

## Debugging a disagreement

If a ROM's recompiled run and `--interp` disagree and the cause isn't
obvious, the aid is block lockstep: clone the `Machine`, run one compiled
block, run the interpreter on the clone to the same key, compare.
