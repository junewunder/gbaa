# Experiment: new-style functions inside a whole game

Question: can the plain Rust that `crates/ir-lab` prints
([ir-loop.md](ir-loop.md)) replace functions in Emerald's native build and
run in the game? The plan below was committed before any code; the results
follow it. Game code is in the private `mods/emerald/ir-real-build/`.

## Plan (written 2026-12-31, before building)

**Functions first.** `FindTaskIdByFunc` (leaf), `IsRunningDisallowed`,
`DoPoisonFieldEffect` (calls others), `CalculateMonStats`, `RunTasks` (calls
through pointers). One that no playthrough case runs is swapped for one that
does, and that is said. At least one must reach a wait or an `Err(Exit)`,
shown from the lift's text.

**How the two styles are to meet** (what the build must settle):

- *Memory*: the body still takes `g: &mut Game`; a typed place becomes a real
  Rust reference into the game's RAM (`g[gTasks][i].func`), so rustc checks
  the borrows. Addresses that may be hardware go through the lift's loads
  and stores.
- *Old calls new*: the lifted function keeps its name and signature and its
  body becomes one call. *New calls old*: a generated wrapper with C's types.
- *Function pointers*: unchanged, an ID called through the lift's table.
- *Exits*: a new function returns `Result` where its lifted form does, and
  its calls take `?`.
- *Stack*: only a function with an addressable local gets stack memory.
- *Waits, interrupts, the CPSR*: a function whose lifted body itself
  touches these is not eligible; one that calls such a function is.

**Checks.** A recording of what `compare-lift` sends the program (keys,
RAM edits) is replayed into both builds, comparing picture, sound and all
RAM but the stack at every frame. `compare-lift` itself runs too. A counter
in each replaced function, in a build of its own, shows that it ran.

**Bars.**

| | Yes | No |
|---|---|---|
| 1. Runs | five functions, one of them reaching a wait or exit, each counted running in a case, every case's verdict as the unmodified lift's | fewer than five |
| 2. Same game | no difference in picture, sound or RAM outside the stack, on any case that runs them | any difference that is the new code's fault and has no fix in the generator |
| 3. Generated | no body or wrapper edited by hand; hand-written support is one shared file | any function needs its own hand edit |
| 4. The check can fail | a wrong constant planted in one replaced function is caught | it isn't |
| 5. Exits | the program stopping inside a new function's call unwinds and exits as before | hangs, panics or a wrong code |
| 6. Speed | frames per second at the lift's own release settings no more than 5% below the unmodified lift's, both for the five and at the largest scale reached | more than 15% below |
| 7. Scale | over half the game's functions replaced at once, and bars 1 and 2 still hold | breaks for good below 300 functions |

Between yes and no is "partly". A missed bar is reported, not moved.

**Steps.** The five; one source file; a few hundred; everything eligible.
Each step is one build. At a break: the smallest cause, and whether a
generator change fixes it or the design can't.
