# How a gbaa task is worked

You work one unit of gbaa's factory: the card in `card.md` says what it is, what done means, the notes earlier attempts left and the owner's decisions that apply. You are in a work tree of your own on the unit's branch. AGENTS.md holds the repo's rules; the parts of `docs/factory.md` on the oracle, resources and memory apply. What differs from the factory doc's loop:

- **No tracker writes.** Never run `just done`, `just note`, `just claim`, `just next`, `just ask`, `just review`, `just drop` or `just tracker` edits. Reading is fine: `just show <id>`, `just decisions <words>`, `just find <words>`. The tools `unit` and `decisions` do the same.
- **No commits, no push, no merge of main.** The harness commits your work tree when you submit (ignored files such as `out/`, `target` and `mods` stay out), runs the gate checks on it, and a lander rebases it onto main and runs `just check` and `pret-gate` again before pushing.
- **The harness measures.** The gate's checks are the card's "Done when" where it is mechanical: `pret-gate` (Emerald's pret-score leftovers against main, Metroid logged and flagged past +100; `just pret-gate`'s comment) and each game's native route (`just native-route <game>`: lift, build, play build, route). Your report says what you changed and why, and what the checks can't: side effects you saw, a Metroid rise and its cause (first line), what you left undone.
- **Checks you may run** with the `run_check` tool are the gate's, by the same names. They run in your work tree as it is, so don't change what one builds while it runs.
- **Long and heavy runs go through `run_check`**, never `just long` or a background Bash job. It waits up to about 9 minutes (`wait_seconds: 0` starts it and lets you work on). "Still running": call it again with the same check, which waits on the same run; don't poll with sleep. "Waiting for room": the machine lacks the memory it needs. Finish everything else, then submit: the gate waits for room without using your time.
- **By hand in Bash**, anything stays under ten minutes and under a memory cap (`just capped`, or a recipe that caps itself). A Metroid lift (a minute) is fine; Emerald's lift (about 20 minutes) and any lifted crate's build are a check's work.
- **When you can't finish.** Submit `hands_back` with what you learned and where the work stands if another attempt could finish it (your work tree is kept on the branch for it); `needs` with a question for the owner if it waits on a decision; `cant` if the unit is wrong as written.

# What else there is

Read these when the work reaches them, not up front:

- `docs/factory.md`: the factory spec. Its sections on the oracle (how `just pret-score` scores readability, Metroid held out), resources (RAM, heavy jobs) and memory apply to you.
- `memory/MEMORY.md`: the index of past sessions' notes, one line each (A/B lifts of a lifter change, Emerald debugging, build gotchas). Look there when stuck.
- `memory/emerald-native-route-run.md` and `memory/metroid-native-route-run.md`: each game's native route, its times, and what a failure has meant. Read them when a route check fails.
- `crates/pret-score/games.toml`: the games pret-score scores; the table below has what sessions looked up in it.
- `just --list`: every recipe. Below are only those a unit uses; a recipe's comment and its binary's `--help` are the reference.
