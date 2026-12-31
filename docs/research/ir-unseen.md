# Experiment: types from an LLM on code it has never seen, twice, and by vote

The code this page names is not on main: it is at the git tag `prototype-unseen`.

Follows `ir-loop.md`. There one LLM round without types did very well on
Emerald, but the model may remember Emerald's decompilation, only one round
was tried, and 79 of 200 planted wrong facts left no sign. Questions: does
it work on unseen code; does a second round add or repair; does agreement
between independent agents, or evidence in the code, catch wrong facts?

## Results (2026-12-31)

Everything here is measured unless it says "inferred". Percentages of claims count a
claim once per agent that made it, so five agents making one mistake count five.

| Bar | Result | Verdict |
|---|---|---|
| 1. Unseen code | fields 99.0% right, parameters 97.3%; 93.6% of struct accesses right (rules alone: 0%) | **yes** |
| 2. Second round, as planned | accesses 93.5% to 94.5%: 1.0 point, 14% of what was missing; 0 right claims broken for 174 added; 10 of 68 wrong claims put right | **missed**; not a "no" either |
| 3. Agreement | claims all five make alike: 97.8% right, holding 92.4% of accesses | **missed**, by 0.2 |
| 4. Planted wrong facts with no other sign | 205 of 209 caught (98.1%), 2.5% of right facts flagged; again on the fresh draw: 106 of 112 (94.6%), 1.4% | **yes, but** see below |
| 5. A rule for accepting facts | on the fresh draw 99.1% right, holding 96.4% of accesses; on round one, where it was chosen, 98.6% and 92.9% | **yes** |

**The catch.** Bar 4 is met because a planted mistake is one agent's alone. The
agents' own mistakes are not: of 174 wrong claims in round one, 109 (63%) were
made by all five. Votes and the code's own evidence together flag 16% of those 174.
Agreement protects from slips, not from what the code doesn't show.

### The acceptance rule

Ask at least two agents apart from each other (five add little: 98.3% right with
two, 98.6% with five). Take a fact if

1. every agent makes it, structs being matched by where they are used, not by name;
2. the code doesn't contradict it (`unseen/evidence.py`: widths, signs, strides, what
   is passed and stored);
3. for a struct's size or a global's type, the code also speaks for it: a stride, a
   step, an allocation, an access through it;
4. as before, behaviour doesn't change and no more places are stuck.

One agent alone is 96.8% right in round one, so the rule takes away 63% of the
wrong claims (110 of 174). It leaves out 15% of all claims, 86% of those right. It holds 90% of the fields
used, but only 50% of the parameters in round one (the rally game's many
number parameters, which nobody claimed); 90% on the fresh draw.
By kind, round one: fields, sizes, pointer targets and results 100% right; parameters
97.9%; signs 97.8%; globals 97.6%. *Inferred:* a sign should be kept
as "not known" unless the code reads it; most of what is left wrong is signs.

### 1. Unseen code

Five agents a set. Access = share of true struct accesses whose claimed struct,
offset and size are all right.

| Program | Struct accesses | Right, agents 1 to 5 |
|---|---|---|
| list / heap / chain / bits | 68 / 55 / 76 / 70 | 94.1 / 87.3 to 94.5 / 82.9 / 100 |
| harbour (A) | 153 | 98.0 |
| loom (B) | 165 | 99.4 to 100 |
| signal (C) | 203 | 90.1 to 95.1 |
| X, a stranger's game | 15 | 86.7 |
| Y, a stranger's game | 51 | 70.6 to 76.5 |

Pooled: signs 96.6% right, pointer targets 98.4%, struct sizes 91.6%, globals 93.5%;
91% of the fields used are found, 58% of the parameters. Stuck places fall
from 1061 to about 112. X and Y have few struct accesses, so their shares are rough.
A second draw of the layouts, three new agents a program: 97.4 to 99.2% of accesses.

### 2. More rounds

Shown the whole program at once, round one leaves little to do. Sixteen
accesses were won, all in Y. Later readers seldom doubt what is in force: 15%
of wrong claims were put right, none withdrawn. By the plan, no third round.

Shown about 12 KB at a time, as a big game would have to be (no bar was set):

| Two chains each on A, B, C | Round 1 | Round 2 | Round 3 |
|---|---|---|---|
| accesses right | 56.2% | 82.6% | 93.5% |
| wrong claims before / put right / withdrawn | | 38 / 10 / 0 | 57 / 29 / 5 |
| accesses broken | | 12 of 586 | 10 of 861 |

The control for round two saw the same new code but no facts. Pooled with
round one it is right on 82.6% too. So a round's gain is the new
code it sees; building on facts adds nothing we could measure, and costs nothing.
But three narrow rounds end where one wide one does (93.5%), and mistakes are put right
once the code that shows them comes into view.

### 3. Agreement

| Round one, five agents | Claims | Right |
|---|---|---|
| all five alike | 4967 | 97.8% |
| most | 375 | 92.8% |
| split | 35 | 28.6% |
| one alone, others silent | 78 | 83.3% |

On the fresh draw, all three alike: 99.0% of 1464. Where all five say what struct and field an access
is, they were right all 3955 times.

The 109 are 22 places. By hand: 6 signs the code never reads (`mood` below), 4
sizes of structs whose tail is never touched, 5 structs taken for their first
member, 3 arrays taken for one element, 4 others. *Inferred:* most
are not in the code to be found, so more agents won't find them.

Evidence from the code alone doesn't sort right from wrong: claims it contradicts were
right 96% of the time, those it is silent on 94.5%, those it backs 98.5%. It helps
where it must speak *for* a claim: sizes it backs were all right (114), sizes it doesn't 82.9%.

### 4. Planted wrong facts

528 planted; 21 change nothing in print, 81 change behaviour, 217 leave more places
stuck, 209 leave no sign. Of those 209:

| Caught by | Round one | Fresh draw (112) |
|---|---|---|
| the other agents' votes | 98.1% | 94.6% |
| any one other agent | 92.2% | 90.6% |
| the code, naming the fact | 24.4% | 28.6% |
| votes or code | 98.1% | 94.6% |

The code catches nothing the votes miss. What escapes is results and parameters no other
agent spoke of; the rule still leaves those out, as nobody else makes the claim.
**No planted fact passed the rule.** Wrong signs are most of what leaves no sign.

### Examples (harbour, layout seed 1; names are the agents')

A queue's end, before and after one round:

```rust
pub fn f_080004c1(a0: u32, a1: u32) {
    let mut value2: u32 = a0 + 220;
    while *Ptr::<u32>::at(value2) != 0 {
        value2 = *Ptr::<u32>::at(value2) + 36;
    }
    *Ptr::<u32>::at(value2) = a1;
    *Ptr::<u32>::at(a1 + 36) = 0;
    *Ptr::<u8>::at(a1 + 16) = 1;
    *Ptr::<u16>::at(a0 + 216) += 1;
}
```
```rust
pub fn f_080004c1(mut world: Ptr<World>, mut customer: Ptr<Customer>) {
    let mut queue: Ptr<Ptr<Customer>> = Ptr::to(&mut world.queue);
    while *queue != NULL {
        queue = Ptr::to(&mut (*queue).next);
    }
    *queue = customer;
    customer.next = Ptr::NULL;
    customer.state = 1;
    world.waiting += 1;
}
```

A test on three structs, one inside another:

```rust
(*Ptr::<u32>::at(a0 + 20) == 0 && (*Ptr::<u8>::at(a1) as i32) < *Ptr::<u8>::at(a0 + 16) as i8 as i32 + *Ptr::<u8>::at(a0 + 26) as i32) as u32
(station.customer == NULL && (customer.size as i32) < station.pulse.level as i32 + station.capacity as i32) as u32
```

A mistake all five made: the C has `s8 mood` and only ever does `p->mood += 2` and
`p->mood -= 5`. Both compile the same for `u8`, which is what all five said.

### Surprises and failures

- **Our rules overrode right facts.** In the fresh draw of signal all three agents said `u32`
  for a counter; the rules made it `u8 *` because the code adds 10 to it
  (`St::settle` takes a given `u32` as "unknown"). Not mended here. A fact an agent
  gives should outrank the rules.
- `struct A *next`, star against the name, was read as a struct holding itself and sent the lifter into
  endless recursion. One answer of 75 did it. Mended in `facts.rs`, with a test.
- Three of the agents given harbour named it a harbour, with ships, tugs and cranes; the word
  is nowhere in what they were given. The writer and the answerers are one
  model family and think of the same things. Layouts were drawn by lot, so this
  can't give them away, but A, B, C are "unseen" in layout more than in idea.
- Two scoring mistakes were mended after a first look: `short unsigned int` wasn't known
  as `u16` (agreement was 97.7% before, 97.8% after), and accesses to
  bitfields weren't counted as held by the rule (85.0% before, 92.9% after).
- Facts about one value in harbour and one function in loom were dropped again and again, not as wrong
  but as the checker has "no form for Phi" there.

### How sure, and what wasn't tested

- *Unseen code works*: high for small programs like these; medium for a whole game.
  X and Y are the only programs by others and hold 66 struct accesses.
- *Rounds add coverage only by showing more code*: medium; two chains, three programs.
- *The rule's 99.1%*: medium. The fresh draw has new layouts and agents but the same
  three sources, where one agent alone is already 98.6% right.
- All agents are one model with one prompt. Another model might not share the 63%; nobody
  tried. Nor a big game, facts on values and cases (not scored), hand-written assembly,
  overlays, or unions beyond chain's.
- 75 agents; every file they opened was their own (336 reads, 0 outside). They were
  shown the project's instructions and the branch's name by the harness, and told to ignore them.

### Doing it again

`unseen/build.sh OUT SEED [SRC]`, `ir-lab ask` and `trace` with `--untyped`, `unseen/ASK.md` as the
prompt, then `score.py`, `rounds.py`, `agree.py` (evidence too), `plant.py` and `audit.py`.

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
