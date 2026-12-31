# Experiment: types from an LLM on code it has never seen, twice, and by vote

Follows `ir-loop.md`. There one LLM round without types did very well on
Emerald, but the model may remember Emerald's decompilation, only one round
was tried, and 79 of 200 planted wrong facts left no sign. Questions: does
it work on unseen code; does a second round add or repair; does agreement
between independent agents, or evidence in the code, catch wrong facts?

## Plan (written 2026-12-31, before any LLM round or score)

Seen before writing this: only the stuck-spot counts of seven `c/` programs
with and without types, and which third-party programs exist.

**Programs.** All names and types stripped (`--untyped`); truth is DWARF.

| Set | What | Compiler |
|---|---|---|
| S | the repo's own `list`, `heap`, `chain`, `bits`, asked about together | agbcc |
| A, B, C | three new, larger programs with invented structs | agbcc |
| X, Y | two GBA games by others, first published after the model's training cutoff; not in git, not named by the prompt | GCC |

A, B, C are written by the same model family that answers, so their structs'
field order, widths and signs are drawn by a seeded script, not by the writer:
what is habitual can't be guessed. X and Y guard against the rest.

**Answers.** Each agent has a fresh context, a file of the lifted form and
the prompt, nothing else; its tool calls are read afterwards. Five agents a set
in round one; two of the five are carried into round two, each to a fresh
agent that sees the new lifted form, the facts so far and what is stuck.

**Scoring**, always over the whole program, after the rules have spread the
facts, and the same for rules alone:

- *Struct match.* A predicted struct stands for the true struct it shares
  most places (parameters, globals, results, fields) with, one to one.
- *Field claim*: offset and size right; sign, and pointer target, scored
  apart. *Parameter claim*: scalar width, or pointer to the matching struct.
- *Precision*: right claims of those made. *Access coverage*: loads and
  stores of a true struct's field for which the claimed struct, offset
  and size are all right, of all such. Code the program's own, not start-up code.

**Bars** (pooled over the six sets, mean over agents).

| Question | Yes | No |
|---|---|---|
| 1. Unseen code | field and parameter precision both 90%; access coverage 70%, and 30 points above rules alone | either precision under 75%, or coverage under 40% |
| 2. Second round | access coverage up 5 points, or a third of what was missing; at most one right claim broken per five added; a third of round one's wrong claims put right | under 2 points and under a tenth of what was missing |
| 3. Agreement | claims all agents make alike are 98% right, and hold 60% of what is to be found | under 95% right |
| 4. Planted wrong facts that leave no other sign | 90% caught by agreement or by evidence, with at most 5% of right facts flagged | under 70% caught |
| 5. A rule for accepting facts | 98% right, 60% of what is to be found | no rule reaches 95% right with 40% |

A third round only if the second meets its first clause. Evidence that is no
LLM: widths of accesses, sign extension, strides and allocation sizes, extents,
what other call sites pass. It is computed from the untyped form, not from facts.

A missed bar is reported, not moved. Sets are also reported one by one: six
sets are few, and claims in one program aren't independent.

### Added after scoring round one, before any second round

Round one, shown every stuck function of these small programs, was near the
ceiling (93 to 94% of struct accesses), so the second round as planned has little
left to add. It is run and judged by its bar all the same. Beside it, with no
bar, **narrow rounds** on A, B and C, as on a game too large to show at once:
each agent sees about 12 KB of functions, the most stuck first; the rules
spread its facts; a fresh agent sees the next 12 KB with the facts in force.
Two chains a program. The control is an agent given the same functions as the second
round with no facts, whose right accesses the scorer pools with round one's: what
round two gets from seeing more code rather than from building on facts.

### Added after scoring agreement on round one, before planting and the fresh draw

The rule to test, chosen on round one's answers (so it needs other data to be
measured on): **take a fact if every agent that answered apart makes it too, the
code doesn't contradict it, and, for a struct's size and a global's type, the
code speaks for it** (stride, step, allocation; accesses through it). Behaviour
checks and "opens no new stuck place" stay, as before.

*The fresh draw*: A, B, C built again with layout seed 2 and given to three new
agents each. The rule's score there is the one that counts for bar 5; round
one's is reported beside it. Sources are the same, only layouts and agents are new.

*Evidence* was adjusted once, on round one's false alarms only: an unsigned
comparison of a word is no evidence against a signed one, and evidence against
a claim counts only if at least as many places speak against as for it.

*Planting*: one right fact at a time, of agents 1 and 2, made wrong; the same
kinds as `plant` has and more (widths, signs, another struct, a shifted field, a size).
"No other sign" is as in `ir-loop.md`: the print changes, behaviour in 400
runs doesn't, no more places are stuck. *Caught by agreement*: more of the other
four contradict the fact than make it. *Caught by evidence*: the code
contradicts the planted fact itself; a new contradiction elsewhere is counted apart.
