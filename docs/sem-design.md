# The `Sem` trait and the per-block IR

Design for decision 3: why the instruction semantics and the IR are shaped
as they are. Code: `crates/armv4t/src/sem.rs` (trait, helpers),
`sem/prim.rs` (the `u32` meaning of the primitives), `sem/arm.rs` (the
ARMv4T semantics, Thumb included, and `execute`), `crates/armv4t/src/interp.rs`
(the interpreter), `crates/analysis/src/ir.rs` (the IR) and `ir/build.rs`
(the IR builder). Each module doc says how its part works; the rules
NanoBoyAdvance settles where ARMv4 says "unpredictable" are comments at the
semantic functions that follow them.

## The idea

Each instruction's meaning is one Rust function, generic over `S: Sem`:

```rust
pub fn bx<S: Sem>(s: &mut S, at: u32, rm: Reg) {
    let target = read_reg(s, rm, at, 8);
    s.jump_exchange(target);
}
```

Decoded fields (`rm`, the address `at`, the S bit, immediates) are plain Rust
values: static. Only `S::V` (a 32-bit value) and `S::B` (a bit) are dynamic.
A `match` or `if` on a decoded field runs once per instruction, at decode
time for the interpreter or at recompile time for the builder, and never
shows up in the IR. That's the whole binding-time story: nothing to analyse.

Interpretations:

| `S` | `V` | `B` | What running a semantic function does |
|---|---|---|---|
| `armv4t::interp` | `u32` | `bool` | executes the instruction |
| `analysis::ir::build::Builder` | `ValueId` | `ValueId` | appends its IR to a block |
| `analysis::vsa::exec::Exec` | `AbsVal` (arena index) | `Bit` (arena index) | computes the instruction's effect on an abstract state: value-set analysis for jump tables (5c) and the far-jump rule (5a) |

The interpreter is checked against SingleStepTests (`just sst`). The
builder is checked the same way through `analysis::ir::eval`, a reference
IR evaluator that shares the interpreter's banking, `msr` masking and exit
handling: `just sst-ir` runs every SingleStepTests case through decode,
build, DCE and the evaluator, then a million blocks of 2 to 6 random
opcodes both ways, which is what reaches the builder's forwarding across
instructions and its cache flushes.

## The trait

All methods take `&mut self` (the builder appends on every call, even for
pure ops). The trait is `Sized` and not object-safe (`when` is generic);
everything is monomorphised.

**Values.** `V` and `B` are separate associated types, so generic semantic
code can't mix a flag with a word: rustc rejects it even though the builder
uses `ValueId` for both.

**Pure ops** are ARM-shaped. `add_with_carry(a, b, c) -> (result, carry,
overflow)` is the ARM ARM's `AddWithCarry`; every flag-setting add,
subtract and compare goes through it (`a - b` is `add_with_carry(a, not b,
1)`), so the carry and overflow rules exist in one place. `shift(kind, v,
amount, carry_in)` is the barrel shifter with a *register* amount;
immediate shifts are mapped onto it by the semantic helpers, which handle
the odd `#0` encodings statically, so a constant amount still prints as a
plain `<<`. Their exact `u32` meaning is in `sem::prim`, which the
interpreter calls, so the two can't disagree.

**CPU state.** `reg`/`set_reg` take r0 to r14 of the *current mode's
bank*; banking is the implementer's business, and they never see r15.
Flags are four separate pieces of state, not bits of a CPSR word, so the
IR has one `SetFlag` per flag and flag liveness can treat each one alone.
`cpsr()` includes the flags, so it reads all four.

**Memory.** `load(width, addr)` and `store(width, addr, v)` are raw bus
accesses. The ARM7TDMI's quirks (a misaligned `ldr` rotates the word,
a misaligned `ldrsh` loads a sign-extended byte) are written in the semantic
functions with pure ops (see `arm::load_word_rotated`), so the bus stays
simple, and when the address is a known constant const-prop folds the
rotation away.

**Control.** `when(c, f)` runs `f` only if `c`; `conditional` skips it
entirely for AL, so unconditional instructions build no guard. `f` can't
return a value, so whatever happens under a condition reaches the outside
only through effects, and the builder can merge it. Exits (`jump`,
`jump_exchange`, `exception_return`, `swi`, `undefined`) end the
instruction. `exception_return` is one op because the SPSR copy and the
jump always come together. There is no "call" op: `bl` is `set_reg(lr,
..)` then `jump(..)`, and decision 8 recognises calls by that pattern (and
by `mov lr, pc; bx rN`), so the semantics don't have to guess intent.

**pc is static.** Semantic functions get `at`, the instruction's own
address, and read pc through `read_reg`, which turns r15 into a constant
(`at` plus the pipeline offset for the form, in `arm.rs`'s module doc).
Writes go through `write_reg`, which turns r15 into `jump`. So `Sem::reg`
and `Sem::set_reg` never see pc, and in the IR every pc read is a constant.
That's what makes literal pools fall out of const-prop: `ldr r0, [pc, #4]`
loads from `const + const`.

## Rules for implementers

**Who owns CPU state.** The implementer. The trait says nothing about
layout. A natural interpreter is a short-lived struct per instruction
holding `&mut Cpu` and `&mut Bus`, plus the instruction's address and an
`Option` for the exit taken.

**How pc is read.** The semantics never ask the implementer for pc: they get
`at` as an argument and add the pipeline offset themselves. The interpreter
keeps pc as "the address of the next instruction to execute" and passes it
as `at`. If a test format stores the pipelined value (SingleStepTests store
r15 as seen by the pipeline), convert at the harness boundary.

**How effects are sequenced.** In call order, applied immediately: a read
sees every earlier write by the same instruction. After an exit on a path,
no more effects happen on that path. The interpreter (in debug builds) and
the IR builder assert this.

**Exits.** An exit records where to go next; it doesn't run anything. If an
instruction finishes with no exit, the interpreter loop advances pc by the
instruction size. `Cpu::execute_decoded` in `interp.rs` is the reference.

**`at` lives in two places.** Semantic functions get it as an argument, but
`swi` and `undefined` take none, and an implementer that enters the
exception (lr = the next instruction) needs it. So the implementer keeps its
own copy of the current instruction's address too: the interpreter already
has it, and the builder records it in `begin_insn`.

## The IR

A `Block` is one guest *superblock* (`ir.rs`'s module doc). Ops with
several results in the trait (`add_with_carry`, `shift`) become several
single-result insts (`Adc`, `AdcCarry`, `AdcOverflow`): a dead carry is
then an unused value, and plain DCE removes it, without projections or
tuple types. `Load` is an effect, not a read: I/O reads can have side
effects and must stay ordered against stores.

**Conditional execution is predication.** `moveq r4, #1` becomes
`if v10: set r4, v17`. A conditional branch becomes a guarded exit, and the
block carries on after it. The builder never splits a block for a
condition code.

**The builder forwards values.** It caches the SSA value of each register
and flag, so `cmp` followed by `beq` uses the `is_zero` value directly, and
const-prop sees values flow from instruction to instruction. Every write
is still emitted, in order; forwarding only saves reads. The cache is
dropped when state changes behind the builder's back: a control-byte CPSR
write (a mode switch rebanks r8 to r14), a flags-byte CPSR write, and any
user-bank write. A control-byte CPSR write doesn't end the block:
registers live in `cpu.r[]` under the current bank, so a mode switch
mid-block is handled by the runtime.

## What flag liveness and const-prop need (decision 9)

How each pass works is the module doc of `analysis::ir::flags` and
`analysis::ir::constprop`. What the IR's shape buys them: a `SetFlag` whose
flag is dead is deleted, and DCE then removes the `AdcCarry`/`ShiftCarry`/
`TestBit` that fed it, which is the point of splitting multi-result ops and
keeping flags separate. Const-prop changes control flow, not only printed
code: a jump target read from a ROM literal is a constant, so `ldr pc, =X`
plans as `Static` or `Call`, and `ldr rN, =X; bx rN` has a known target
whose blocks join the function.

**Sync points inside a block.** There are none: IRQs are taken only at a
block exit's tick (decision 11). A flag dead on every static edge can
still be seen there, because an IRQ handler may save the CPSR (Emerald's
`IntrMain` does), so each exit's yield path writes the flags liveness
deleted (structured-codegen-design.md, step 2).

Not done yet: const-prop's entry values across blocks (a block's `GetReg`s
before any cache flush read entry values a CFG-level pass could fill in),
and stores to constant I/O addresses as direct handler calls.

## The abstract interpretation (#17)

`analysis::vsa` runs the same semantics with `S::V` an index into a
per-instruction arena of `AbsVal`s, since a value set isn't `Copy`. The
trait needed no change. Notes for later readers:

- A flag is a range predicate over a named unknown (`Bit::Pred`), so
  `cmp r0, #7` followed by `bhi` narrows r0 with no knowledge of `cmp`:
  `add_with_carry(r0, !7, 1)` gives C as "r0 ≥ 7" and Z as "r0 = 7", and
  `hi` is `C & !Z`.
- Values keep `sym + off`, so registers related by a constant narrow
  together, and `op(sym + off)` for a shift or multiply by a constant, so an
  index scaled before its check narrows too.
- `when` splits the state on the condition and joins after; exits come back
  with the state they left with.
- Entry sp is assumed word-aligned, which `load_word_rotated`'s `addr & 3`
  needs to fold for stack slots.

## Approved by june (2026-10-19, PR #11)

june approved this design and took all three picks offered to her:

1. **Conditional instructions are predicated**: guards on straight-line
   superblocks, not IR basic blocks.
2. **ARM-shaped primitives**: `add_with_carry` and the barrel `shift`, not
   tiny compare/select ops.
3. **`swi` ends the block** (`Exit::Swi { comment, next }`), not an inline
   call effect.

## Choices and the alternatives rejected

- **pc as a static argument** rather than `reg(PC)` with the implementer
  adding the offset: the offset depends on the instruction form (8 or 12),
  which only the semantics know, and a static pc makes every pc read a
  constant in the IR.
- **Separate `B` type** rather than flags as `u32` 0/1: rustc catches
  mixing them, and the printer can emit `bool`.
- **Flags as four pieces of state** rather than a CPSR word: per-flag
  liveness needs per-flag writes.
- **`AddWithCarry` and an ARM-style `shift` as primitives** rather than
  small ops (compare, select) composed in each semantic function: one
  definition of each rule, short IR, and const-prop still folds them when
  the operands are constant. Cost: the codegen prints them as helper calls
  when the operands aren't known.
- **Raw bus loads** rather than loads with ARM7TDMI rotation and sign
  extension built in: the bus implementation (runtime, abstract
  interpreter) stays simple, and the quirk is written once in the
  semantics.
- **Predicated superblocks** rather than splitting conditional instructions
  into IR basic blocks (a CFG inside each block): the block stays one
  straight line, so the backward and forward passes are single loops, and
  the printer can turn guards back into `if`s. Cost: a long run of
  instructions under the same condition repeats its guard on every effect.
- **`when` with a closure that returns nothing** rather than an
  if-then-else that merges values (phi-style): merging happens only through
  state, which the builder already tracks.
- **Split single-result IR ops** rather than tuple results with
  projections: dead flags fall out of ordinary DCE.
- **Separate exit methods** rather than one `exit(Exit)` method on the
  trait: each has different static arguments, and the trait reads as a list
  of what the CPU can do.
- **Generic methods, no `dyn Sem`**: zero-cost interpreter, and `when` can
  take a closure.
- **`V = TokenStream`** was the original plan; decision 3 already rejected
  it because backward analyses need an IR.
