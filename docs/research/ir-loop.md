# Experiment: a value level and a program level before Rust, and an LLM in the loop

Question: rebuild the back half of the native lifter around our own
intermediate representation (values, then a program tree, then a plain
printer), with an LLM changing that representation in a loop? This page is
written in two parts: the plan below was committed before any code; the
results follow it. Game code is not quoted here (`mods/` has the examples).

## Plan (written 2026-12-30, before building)

**Functions.** Eleven of Emerald's:

| Function | Why |
|---|---|
| `IsRunningDisallowed` | asked for; a bitfield and a short-circuit |
| `DoPoisonFieldEffect` | asked for; a loop over a pointer |
| `FindTaskIdByFunc` | small leaf, with a loop |
| `GetMoveTarget` | a switch |
| `IsPlayerFacingSurfableFishableWater` | stack locals passed by address |
| `RunTasks` | a call through a function pointer |
| `CalculateMonStats` | arithmetic, division, repeated macros |
| `Cmd_getexp` | the big one, 2,468 bytes |
| `AnimTask_FrozenIceCube`, `Cmd_PlayGame_Member`, `DequeueRecvCmds` | random: the three lowest sha256 of `ir-loop:<name>` among 11,124 C functions of 40 to 600 bytes |

**A. Does a deterministic value and program level give regular Rust?**
Measured on the eleven: whether each converts; whether it agrees with the
ARM interpreter (values, tree, and the printed Rust compiled); pret-score's
leftover counts for today's lift and for the new print. Measured on the
whole game: how many functions convert, and of a random 1,000 how many
agree with the interpreter.
*Yes*: 8 of 11 convert, agree, and print with no register-named variable,
no stack pointer and no raw address C doesn't have; leftovers in total at
most half of today's; and 80% of the game converts. *No*: fewer than 5 of
11, or under 50% of the game.

**B. Does the loop compound?** Deterministic rules to a fixed point, the
stuck spots listed, one LLM round (fresh context, no C), the rules again.
A closed spot is *direct* if the LLM's change names it and *indirect* if a
rule closed it afterwards, in that function or another. Run twice on the
same connected group of functions: with pret's types, and with none (a game
with no decompilation).
*Yes*: at least 0.5 indirect per direct in one of the two, and a third of
the accepted changes close something they don't name. *No*: under 0.2 in
both.

**C. Can we trust it?** Every level runs against the ARM interpreter on the
same inputs. Plant at least 100 wrong rewrites and 20 wrong facts.
*Yes*: 95% of those that change behaviour are caught, and half of the
loop-free functions under 100 bytes can be proved equal by a solver in ten
seconds each. *No*: under 80% caught.

**D. Who needs the stack pointer?** Over the whole game: how many functions
need no `r13` once saved registers, spills and stack arguments are values,
how many need only addressable locals, and what forces the rest.
*Yes*: 80% need neither the pointer nor raw stack memory.

**E. What should the LLM read and edit?** The same stuck functions in two or
three textual forms, and facts, rewrites and rules as answers: accepted
changes, wrong ones, tokens. Descriptive; no threshold.

A failed or changed threshold is reported, not moved.
