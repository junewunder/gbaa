# Function signatures: the summaries against the prototypes

Unit `native/lift-signature-holes` (2026-11-24). A lifted function whose
names files give a prototype takes its parameters and gives its result
from it (`crates/codegen/src/native/shape.rs`, its module doc). This page
is what the summaries alone give (`gbaa-lift --no-prototype-shapes`, the
shapes a game with no decomp gets), why they keep four registers where
they do, and what the prototypes they refuse showed. The counts are lines
of the lift's `report.txt` (`summary holes by kind`, `the summaries'
shapes against the prototypes`, `prototype refused`).

## Why the summaries keep four registers

Nearly all of it is one hole passed up the call graph: a function whose
callee may break the callee-saves proof can't be proven itself, so a few
hundred root causes (indirect calls, chiefly) leave thousands of callers
four-register. On Emerald, 3,358 of the 3,912 functions with a summary
hole have it through a callee, and 511 through an indirect call with an
incomplete callee set (main f5a9e40). No caller in either Emerald or
Metroid rests on a callee's stopped run alone: the holes are the
functions' own.

## Where both speak

Emerald's summaries agree with pret on 82% of the functions they shape.
Metroid's agree on almost none: one jump by value to an unknown place
makes every function's results all four registers (the report's `read
after a tail call by value: {r0, r1, r2, r3}`; Emerald's is `{r0}`), since
any function might be where it goes. Parameters are the better half: an
unworked game's summaries get them right but for the reads they can't
rule out (an indirect call taken to read all four, GCC's push of r3 to
keep the stack aligned) and the parameters C declares and never reads.

## What the summaries refuse, and why

A prototype is refused only on a proof: an instruction (the function's,
or at the end of the callees it passes the register on to) or a BIOS call
reads a register the prototype doesn't pass; a caller's instruction reads
a result the prototype doesn't return, also through `return f(x);` and
falls; it returns a result as it came that it isn't passed; it takes or
gives r4-r11. An indirect call's "reads all four" is no proof.

- **Emerald's `GetMonData`, two forms.** Most of Emerald's refusals were
  r2 read by one function. pret declares `GetMonData` both with two
  parameters and with three (`GetBoxMonData2`, `GetBoxMonData3`, one
  address), so a call of the two-parameter form passes whatever r2 holds,
  and `GetBoxMonData` reads it (for the fields that copy out, a
  nickname). Taking the prototype there is right wherever the field is a
  number and wrong where it isn't; only a per-call reading of the field
  could tell. The owner's call (2026-11-27): trust pret's two-argument
  form at these calls. Since `readable/lift-proto-two-forms` `pret-names`
  writes a function's other headers' declarations as `forms`, and a
  register a form doesn't pass, passed on to that function, proves no
  read (`shape::Forms`).
- What's left are real reads: functions that take r4-r11 from their
  callers; m4a's `ply_xwait` reading r2 itself; Metroid's IRQ callbacks,
  whose dispatcher reads r0 after them, and its save routines reading r3
  or r1; and in the C test programs' GCC builds the push of r3 that keeps
  the stack 8-byte aligned.

The refusals are conservative: none is a wrong prototype. A wrong one the
summaries can't see (a read past a hole) is what the native check and
fn-check catch, as the planted control in `lift-check.toml` shows.
