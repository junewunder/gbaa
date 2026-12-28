# The mod benchmark (draft)

The finish line (`docs/factory.md`, Goal) is that a game can be modded by
editing its native lift. This measures it: the same model makes the same mod
twice, once from the lift alone and once from pret's C alone, and we compare.
Nothing here is built yet, and june hasn't set the pass marks.

## The mods

The lift and C sizes are lines of the main function, counted 2026-12-28 at
d702112f1. The solver gets only the "What the player sees" text. Finding the
function is part of the task.

| | What the player sees | Main function | C | Lift |
|---|---|---|---:|---:|
| 1 | You can run indoors. Tiles that forbid running still do. | `IsRunningDisallowed` | 7 | 21 |
| 2 | A Pokémon is shiny 1 time in 512, not 1 in 8,192. | `IsShinyOtIdPersonality` | 8 | 13 |
| 3 | A Pokémon learning a move may forget an HM move. | `IsHMMove2` or its callers | 10 | 32 |
| 4 | Trainers pay half as much again, and the message says the new amount. | `Cmd_getmoneyreward` | 11 | 39 |
| 5 | Outside battle, poison stops at 1 HP and nothing faints from it. | `DoPoisonFieldEffect` | 35 | 69 |
| 6 | Buying Poké Balls gives one Premier Ball for every ten, not one in all. | `Task_ReturnToItemListAfterItemPurchase` | 15 | 34 |
| 7 | When a Repel runs out and the bag has a Repel, Super Repel or Max Repel, the weakest is used up in its place, with no message. | `UpdateRepelCounter` | 23 | 53 |
| 8 | Wild Pokémon are never more than 5 levels below the first in the party. An egg in front changes nothing. | `ChooseWildMonLevel` | 36 | 73 |
| 9 | Running from a wild battle always works. | `TryRunFromBattle` | 79 | 162 |
| 10 | A Pokémon at level 20 or above gains no Exp. until you have two badges. The others still get theirs. | `Cmd_getexp` | 275 | 797 |

1 to 5 and 9 change a rule. 6, 7, 8 and 10 add something the game doesn't do.

## Judging one try

Each mod has a hidden check with three parts:

- **It works.** A scripted run from a saved start reaches the case, and the
  variables it should change are read by pret's names.
- **Its edges hold.** The exceptions in the text, such as the egg in mod 8.
- **Nothing else moved.** A run that never meets the mod matches the unmodded
  game.

Both sides are read the same way: the lift's build runs natively, and the C
is built with pret's compiler and run in mGBA. Before a mod counts, a
reference answer in each form must pass its check, and a plausible wrong
answer must fail it.

## Running it

- One model for both sides, three tries for each mod and side: 60 sessions.
- The solver works in a folder holding only its side, its build command and
  the task. It can build but doesn't see the check. No web, no other checkout.
- The lift and the C carry the same names and types, so the comparison is of
  the code's shape. A model may remember pret's C, which helps both sides and
  hides some of the gap.
- Record: passed or not, tokens, wall time, builds, and which part failed.

Three mods on Metroid, the held-out game, show whether the lift is only good
on Emerald. Whoever designs lifter rules must not write or read those.

## Pass marks (proposed)

- The lift passes at least 80% as often as the C.
- Its passing tries use at most twice the tokens.
- No mod that the C passes every time is failed every time from the lift.

With 30 tries a side, a gap under about 20 points could be chance.

## Order of work

1. The runner and mods 1, 5 and 8, end to end. This shows whether the checks
   work and gives a first reading.
2. The other seven, then the 60 sessions.
3. The Metroid three.
