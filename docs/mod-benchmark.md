# The mod benchmark (draft)

The finish line (`docs/factory.md`, Goal) is that a game can be modded by
editing its native lift. This measures it: the same model makes the same mod
twice, once from the lift alone and once from pret's C alone, and we compare.
Nothing here is built yet, and june hasn't set the pass marks.

Three levels (june, 2026-12-28):

1. **Small edits**, ten of them. Are we ready to mod at all?
2. **Quality-of-life mods with some UI**, five of them. Can we make the mods
   people want?
3. **Two big projects**, which are what the lift is for: a team builder that
   replaces most of the menus, and native multiplayer with lobbies on a
   server that friends join. june judges these by playing them. They have no
   success rate.

Levels 1 and 2 are compared with pret's C as below.

## Level 1: small edits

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

## Level 2: quality of life, with UI

All five exist in Emerald Rogue or pokeemerald-expansion, so we know they fit
the game. The solver isn't told that, and none of their code is copied.

| | What the player sees | Starts from |
|---|---|---|
| A | In a wild battle's menu, B moves the cursor to RUN and B again runs. In a double battle B still goes back to the first Pokémon. | `HandleInputChooseAction` |
| B | R in a wild battle's menu throws the last ball used. A small prompt shows the ball and how many are left, and is absent when it can't be thrown. | the same, and a new sprite |
| C | The move menu says whether the move is super effective, not very effective or has no effect on the target. | `HandleInputChooseMove`, `TypeCalc` |
| D | Each Pokémon's types show beside its HP box. | `CreateBattlerHealthboxSprites` |
| E | When a Repel runs out, a prompt offers another from the bag. | `UpdateRepelCounter`, and its script |

A picture check joins the hidden check: the new thing is on screen where it
should be, gone when it should be, and overlaps nothing.

## Level 3: what stands in the way

Not yet known to work from a lift, and each needs a small trial first:

- **New graphics.** No lift mod has added a sprite, tiles or a font of its
  own. B and D need this before the team builder does.
- **A new screen.** No lift mod has added a whole menu.
- **The network.** The native programs have no link cable or netplay.
  `docs/decisions.md` lets a mod use the network like any Rust program, but
  gives it no rollback, so multiplayer here is the game sending messages. The
  rooms and codes in `gbaa-server` may be reusable.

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

- One model for both sides, three tries for each mod and side: 90 sessions.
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

With 45 tries a side, a gap under about 20 points could be chance.

## Order of work

1. The runner with mods 1, 5 and 8, and mod A, end to end. This shows whether
   the checks work and gives a first reading at both levels.
2. One new sprite drawn by a lift mod, for B and D.
3. The rest of levels 1 and 2, then the counted sessions.
4. The Metroid three.
5. june picks which big project goes first.
