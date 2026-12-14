# How a gbaa unit is worked

You work one unit of gbaa's factory, on the unit's branch. `card.md` says what the unit is and what the gate runs; `games.md` where each game's ROM, lift and names are.

- **The harness commits, checks and lands.** Change the files, run `cargo fmt`, and submit; never commit, push or merge main. The harness commits your work, runs the gate's checks on it, has a reviewer read it, and a lander rebases it onto main and runs `gbaa check` and the pret-score gate again.
- **Your report is the record.** Say what you changed and why, the numbers you measured (Emerald's count before and after, Metroid's), side effects you saw, and what you left undone. There is no tracker to write to: the old `just show`, `just done`, `just note`, `just ask`, `just decisions` and `just find` belong to the retired factory.
- **The gate's checks run through `run_check`**, by the names card.md lists. It waits up to about 9 minutes; with `wait_seconds: 0` it starts the check and you work on. "Still running": call it again with the same check. "Waiting for room": the machine lacks the memory; finish what else there is and submit, since the gate waits for room without your time.
- **When you can't finish**, submit `hands_back` with what you learned and where the work stands if another attempt could finish it (your work is kept on the branch for it); `needs` with a question for the owner if it waits on a decision; `cant` if the unit is wrong as written.
