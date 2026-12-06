# What holds the function words

What the function-address flow (`crates/codegen/src/native/fnref.rs`;
`docs/native-stage-b.md`, piece 3) was found to lose its words to, on agb
programs and on C games, and which ideas were tried and dropped. The rules
that came of it, and the switches that measure them (`GBAA_FNREF_WATCH`,
`GBAA_FNREF_OFF`, `GBAA_FNREF_TRACE`), are the module doc's; each unit's
counts are its tracker evidence. Measured on quack, 2026-11-13 to
2026-11-21.

## On agb programs: no one kind of read

Three units in a row (the heap by allocation site, call-site context,
loads through unknown addresses) each made the flow more exact without
moving affine's count of words not proven by more than one. Traced word
by word on the parked function-flow branch (2026-11-13, before main's
`Ref` tokens, never re-measured on main): no one kind of memory read
holds the words, so no unit that makes one kind exact moves the count.
Two kinds together do. With the loads that read everything (through a
pointer the run dropped) and the reads through a pointer "anywhere in an
object" both made to give nothing, affine's words not proven go from 55
to 41; with either alone, 55. Both are about stack frames: loads through
a pointer into a caller's frame at or above the callee's entry sp, which
the run can't place, and reads by a pointer moved in a frame by an index
(an array of (value, function) pairs read like `core::fmt::write`'s
arguments). That is why stack frames are one unit (pointers into stack
frames kept exact, `native/fnref-frame-pointers`, parked), and a falling
count on affine is a fair check for it.

A second road, measured as built: a call passes r0 to r3 to its callee and
took back what the callee's returns held, whether or not it reads or sets
them, so a function's address left in a scratch register travelled the
whole program (on native-irq-hold, one handler's address was passed in
r3 39 times and returned 36 times before it was held at the reset's
`swi`). That is the registers' rule now ("Registers at a call" in the
module doc).

## On a C game: something else

The same question on Metroid Zero Mission (old GCC, 2,623 functions; main
at dac9dd7f): what holds affine's words was not found holding Metroid's.
Nothing at the 19 instructions that hold 727 of its 734 held words, and
no road of the 20 words watched, goes through a stack frame, a heap
object or a formatter's argument array. So frames, the object split,
call-site context and the heap by allocation site are agb work, and
Metroid's count needs none of them. What held Metroid's words was
registers and what old GCC does with them (a handler left in the register
it was called through, `adds rd, rs, #0` as a move, `cmp x, #0` whose
carry nobody reads, `r0 != 0` as `negs; orrs; lsrs`), where a ROM table
ends, and struct tables read by one field. Each became a rule: Metroid
went from 37 words proven to 690 (2026-11-21), most of it from the
first, a BIOS call holing only the registers it reads (37 to 466).

The pile is the exception, on the larger games. It held 13 of Metroid's
words, but it was the first road of most of Nightmare's (2,523 of 4,054
held words first held by a pile read) and the largest share of Emerald's
(3,701 of the 9,031 held when its run stopped; 2026-11-13). C has no
allocator to split by: its pile is stores through pointers into globals.
Splitting the pile by global, by the value sets' bounds on each store, was
tried and gained nothing (commit c3954b9, reverted): the bounds placed 246
of Metroid's 3,898 unplaced store sites, and Nightmare's pile-read holds
stayed at 2,529 to 2,530. Nightmare's pile is stores at a RAM array's
literal plus an index.

## Where a table ends: checked against the decomp

The table-ends rule takes on trust that a literal indexed from at an
entry or more past another table's start is a table of its own, not
`&TABLE[k]` of the same table indexed both ways; that the literal the
bounds start at is the one the load indexes from; and the 4 KB it looks
back for a record. It was held to metroidret's `mzm_us.elf` (built
byte-identical to the ROM), every ROM read of the Metroid run logged with
and without the rule (2026-11-14): no read cuts a data object with
function words in it short, and the function words read past the end of
the object a read started in fall from 654 to 3. Of the 640 table starts,
3 are fields, 301 at a symbol's start, most others inside a function's
code, and four inside data the code indexes from a fixed offset into,
none with function words.

## Tried and dropped

- **Running an op on a large set token by token** (with the GCC-moves
  rules): native-tasks never settled, a set growing by its step each
  round.
- **Reading only the cells inside a pointer's RAM object**: exact, but an
  object as cut then ran over hundreds of globals: a round of 100 s on
  Metroid, the holes tripled.
- **Ending a RAM object where the value sets' bounds on its accesses
  end**, dropped at review: a bound past the real array cut into the next
  object, and not every use of an array is an access the bounds cover.
  The top 256 bytes of IWRAM (the BIOS's stacks, IRQ flags and vector)
  end the last object instead.
- **Making only the two shared cells (the stacks', the any-object) always
  a `Ref`**: Emerald slower than before. Per-op sampling of the last
  rounds found nothing standing out.
- **Joining only the tokens a value lacks, and capping what a load takes
  of a cell at a constant address**: not needed once a function in RAM
  kept its own cell (`fn_cell`), which was the cost on WarioWare and
  Emerald with the RAM pointers on.

## Where it stands

The RAM pointers, the heap by allocation site and the registers' rules
are on by default since 2026-11-21 (`native/fnref-ram-default`; each
`=0` turns its piece off). The precision they add shows on the C programs
and Metroid, not yet on Emerald's call sets: 103 of its 554 indirect
calls have a complete set, and 451 are incomplete for ROM reads the run
gives up on.
