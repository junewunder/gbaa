# Experiment: a value level and a program level before Rust, and an LLM in the loop

The code this page names is not on main: it is at the git tag `prototype-new-lifter`.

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

## Results (2026-12-31)

The prototype is `crates/ir-lab` (its commands are listed in
`src/main.rs`); the examples, with game code, are in the private
`mods/emerald/ir-loop/`. The thresholds above were not moved.

| Experiment | Bar for yes | Result |
|---|---|---|
| A. Regular Rust | 8 of 11 functions, leftovers halved, 80% of the game | **yes**: 11 of 11, 883 to 378, 98% of the game |
| B. Compounds | 0.5 indirect per direct in one setting, a third of facts reach further | **yes** without a decompilation's types; weak with them |
| C. Trust | 95% of wrong edits caught, half of small functions proved | **half**: proofs 93%, but runs alone catch 81 to 90% |
| D. Stack pointer | 80% need none | **yes**: 91.7% need no stack memory |
| E. Form | none (descriptive) | all three forms closed the same spots |

### A. Regular Rust, by rules alone

- The eleven functions: all convert and all agree with the ARM interpreter
  (1,052 runs, on the program tree). Leftovers by `pret-score`'s count 883
  to 378; lines 1,255 to 587. Compiled as Rust, all eleven build and nine
  agree; the other two had no comparable compiled run.
- Whole game, 14,704 functions in both and in the C: leftovers 328,193 to
  158,634. No register-named variable (92,589 before) and no stack
  arithmetic (33,680 before). **Casts got worse, 66,179 to 108,892**, and
  raw addresses hardly moved, 14,637 to 13,612.
- Agreement: of 15,427 functions the value level has 15,137 agreeing and 73
  differing, the tree 15,104 and 68 (8 inputs each; 138 had no run to compare,
  117 didn't convert). Those differences looked at were mostly the
  test's (random indexes past a stack array); not every one was examined.
- A random 1,000 as compiled Rust: 985 build, 826 agree, 1 differs, 158 had
  no comparable run. The one: a shift by 32 or more, which ARM and Rust do
  differently.

### B. Does the loop compound?

Two source files picked by rule (most stuck spots in game code; most stuck
spots that aren't raw accesses), one round each by a fresh-context agent,
with the names file's types and with none. "Closed" compares the lists of
stuck spots, by code address, before and after.

| | types known, 1st | types known, 2nd | none, 1st | none, 2nd |
|---|---|---|---|---|
| Facts given, dropped by the check | 19, 0 | 52, 0 | 120, 0 | 151, 3 |
| Stuck in the group, before and after | 80, 2 | 43, 10 | 177, 2 | 220, 12 |
| Closed in functions a fact names | 40 | 33 | 206 | 241 |
| Closed elsewhere, by the facts as given | 38 | 41 | 669 | 12,489 |
| Closed elsewhere, by inference from them | 0 | 0 | 1,301 | 2,753 |
| Newly opened | 0 | 7 | 717 | 652 |

- Without types, one round over 24 functions took the whole game's raw
  accesses from 84,482 to 69,682. Counting only what inference closed,
  which is the strictest reading, the ratio is 1.5 and 0.2; counting
  everything outside the functions named, 9.6 and 63.
- **The bar was badly written.** It asked for the ratio inside the group.
  There it is 0.95 and 0 with types, 0.03 and 0 without, because
  the agents had typed the group itself completely; the reach is
  outside it. It is met by the letter only by the first file with types.
  The bar should have counted the whole game, and the "yes" above rests on that.
- With types known the rules had already carried them everywhere. Facts
  still closed as much elsewhere as where they were given, from a few of them:
  what a lookup returns for one index, and one struct's layout.
- Facts tried one at a time by leaving each out (names excluded): 3 of 9,
  0 of 12, 4 of 12 and 6 of 12 closed something in a function they don't
  name. Some that closed nothing were backed up by another.
- **Were the spread types right?** Judged against pret's prototypes
  afterwards, for the second file without types: of 1,841 struct types
  carried on, 1,625 could be compared and 1,572 (97%) match. Most of the
  rest take a struct for its own first member.
- Neither group had a second LLM round, so "and so on" is untested.
- **Rules.** Reading the stuck list suggested one fixed rule (an allocator's or
  lookup's result by its constant argument) that closed 56 of the first
  group's 132 raw accesses with no LLM; it is in the baseline above.
  Then an agent was asked for new general rules: in 35 minutes it wrote two.
  One, layouts from accesses, took the game's raw accesses from
  10,709 to 9,738. The other closed 1,923 more by naming a whole storage
  unit after all its bitfields: correct, counted as closed, and
  harder to read. It is off by default. A rule writer optimises the count it
  is given.

### C. Can we trust it?

- **Wrong rewrites.** 2,830 single mistakes in values. Set aside 155 the
  solver proved harmless. Of the 2,512 known to change behaviour 40 runs caught
  81%; at 400 runs (931 mistakes) 90%. The solver found 382 of the 471 that 40
  runs missed. 163 couldn't be settled either way. So runs with the solver
  catch 96% of the known ones, 91% if every unsettled one is a miss.
- **Proof.** 10,627 functions are under 100 bytes; 9,600 have no loop. The
  solver proved 8,900 of those (93%) in ten seconds each: for every input, the
  value level calls, returns and writes what the machine code as first
  read does. One it says can differ, a table longer than the question
  tells it about. The rest: 157 no answer in time, the others not
  askable (an addressable local, a function that never returns).
  *Not* covered: the first reading of the machine code (tested by runs), and
  the step from values to the tree and to Rust. Assumed: aligned accesses,
  no pointer into the function's own frame.
- **The solver found a real bug in the rules**: one compared a sign-extended
  byte with a zero-extended one by their low bits. All 15,427 functions
  had been through random runs; on the function it hit, it took 1,481. The
  rule is gone.
- **Wrong facts.** 200 lies: 62 changed nothing printed. 32 changed behaviour: 25
  caught in 40 runs, 7 only in 2,000. 106 left behaviour as it was; 27 of
  those opened new stuck spots, and **79 left no sign**. Running code can't
  tell a wrong description from a right one, so a fact stays a guess
  until something else agrees with it.
- The checker must not take its inputs from the fact it is checking: told a
  parameter is a byte, it tried only bytes. The numbers above are with that
  fixed; the B rounds were checked before the fix.

### D. Who needs the stack pointer?

Of 15,427 functions 14,352 use `r13` in machine code. 14,140 need no stack
memory at all; 329 need addressable locals of known size; 877 need them with a
guessed size; 81 didn't convert. What forces the 1,940 objects is mostly
passing an address to a callee. How many of the 877 could be sized by looking
into the callee wasn't tried.

### E. What should the LLM read and edit?

The same 30 functions, types known, one agent each:

| Form | Tokens | Facts | Spots closed |
|---|---|---|---|
| Values only | 68,022 | 8 | 78 of 80 |
| Program only | 72,619 | 29 | 78 of 80 |
| Both | 82,613 | 19 | 78 of 80 |

One run each, so the differences may be noise. The program alone hid the numbers
a general fact needs, so its agent repeated one fact for 16 functions. Neither
could say "these two conditions are one", which the two labels left need.
Types were the facts that mattered; rewrites were always accepted and
rarely closed anything.

### Held out: Metroid: Zero Mission

Scored once at the end, with no rule changed after. Values: 2,560 of 2,614
functions agree, 5 differ. Tree: 2,424 agree, 131 differ, 125 of them only in the upper
bits of an argument declared as a byte. No stack memory: 95.7%. Proved: 1,121
of 1,171 small loop-free functions.

### Not tested

- The game built and played on this output. Nothing here handles
  interrupts, sound, code in RAM, functions that suspend, or `Result`
  exits, all of which today's lift does.
- A second LLM round, other models, a model that doesn't know the game.
  The agents were told not to use a decompilation; they may remember it.
- Speed of the printed Rust, and its borrow checking as a whole program.
