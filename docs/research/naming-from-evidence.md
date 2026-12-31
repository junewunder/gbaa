# Experiment: names from evidence, starting with what is certain

Question: how do we get LLMs to give good names and types to functions,
globals and fields in a game with no decompilation? june's idea: start from
what can be known for certain (the text, once its encoding is worked out; BIOS
calls, hardware registers, library code) and work upward through the callers.
Earlier work: `naming-sample.md`, `naming-prior-work.md`.

The plan below was committed before anything was built or run. Results follow it.

## Plan (written 2026-12-31, before running)

**Games.** Scored: *Last Leaves* (github.com/chickendude/LastLeaves `66df730`,
C, August 2026, a battle RPG with a proportional font) and *Super Wings*
(github.com/mukunda-/superwings `2a5e58a`, C, a shooter with a story, a
compressed font). Both are human-written with almost no public attention. Built
outside the repo, stripped. Both store text as ASCII, so for the text test each
is also built with its characters and font shuffled into a secret order; the
functions are the same. Real-world check: Kirby: Nightmare in Dream Land.
Emerald isn't scored and Metroid: Zero Mission isn't read.

**Sample.** 40 game functions a game (all of them if fewer), a third each
small, middle and large by instructions, drawn with seed 20261231. Library
functions and `main` are left out.

**Arms**, each a fresh agent that sees only a text file: no title, no source, no paths.

| Arm | Sees |
|---|---|
| code | the function as `ir-lab` prints it, everything else unnamed |
| +anchors | also hardware registers, BIOS and library functions by name |
| +strings | also the decoded text each function reaches |
| +both | anchors and strings |
| second pass | both, with the first pass's names on callees and callers |
| whole program | one agent reads every function with both, and names functions, globals and fields together |
| +types | second pass, with field and global names |
| +runtime | second pass, with when each function ran and what it wrote |

A namer may say "unknown", gives its evidence, and says how sure it is.

**Judging.** Agents who see the true source with the name hidden, and the
candidate names shuffled, all in one spelling style, the human's among them.
Score 0 to 3 as in `naming-sample.md` (3: a reader would predict what it does
and why), and a separate mark for a misleading name. Two judges a function.
Abstaining counts 0 in means "over all functions" and is left out of means
"over names given".

**Bars.**

| | Bar |
|---|---|
| 1. Text | on the shuffled builds: 95% of characters and 90% of strings right in each game |
| 2. Anchors | 98% of rule-given names right; 10% of all functions named; half of game functions within one call of one |
| 3. Good names | best arm: 60% of sampled functions get a name scoring 2 or more; at most 10% of names given mislead |
| 4. Evidence helps | best arm beats code only by 0.5 points over all functions, 95% interval above 0, in both games |
| 5. Wrong names can be spotted | keeping only confident or agreed names halves the misleading rate and keeps 60% of the useful names |
| 6. Types and names help each other | 0.3 points in either direction |
| 7. No leak | fresh agents don't identify the game; names guessed without code average at most 0.3 |
| 8. The judge works | human names average 2.5; the two judges' weighted kappa is 0.6 |

What each kind of evidence adds is reported whatever it is. Code only, +both
and the whole-program arm are named twice, to see how far one run can be trusted.
A missed bar is reported, not moved.
