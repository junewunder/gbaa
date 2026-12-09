# How a gbaa task is worked

You work one unit of gbaa's factory: the card in `card.md` says what it is, what done means, the notes earlier attempts left and the owner's decisions that apply. You are in a work tree of your own on the unit's branch. AGENTS.md holds the repo's rules; the parts of `docs/factory.md` on the oracle, resources and memory apply. What differs from the factory doc's loop:

- **No tracker writes.** Never run `just done`, `just note`, `just claim`, `just next`, `just ask`, `just review`, `just drop` or `just tracker` edits. Reading is fine: `just show <id>`, `just decisions <words>`, `just find <words>`. The tools `unit` and `decisions` do the same.
- **No commits, no push, no merge of main.** The harness commits your work tree when you submit (ignored files such as `out/`, `target` and `mods` stay out), runs the gate checks on it, and a lander rebases it onto main and runs `just check` before pushing.
- **Your report is the evidence.** Submit `done` with what you measured, the numbers before and after, and the commit each was measured at (`git rev-parse HEAD` when you measured). The card's "Done when" is what the report must show. A number from before your last change doesn't count.
- **Metroid is held out.** Log Metroid's score every time you measure Emerald's, in the report. A rise is not a failure, but a large one goes in the report's first line.
- **Checks you may run** with the `run_check` tool are the gate's: they're what decides whether your work is handed to the lander. Run them before you submit.
- **Long runs.** A Bash call stops at 10 minutes. Anything longer (a lift, `just lift-check`, `just check`) runs as `just long start <name> -- <command>` and is waited on with `just long wait <name>`. Heavy tools run under a memory cap (`just capped`, or the recipes that already use one).
- **When you can't finish.** Submit `hands_back` with what you learned and where the work stands if another attempt could finish it; `needs` with a question for the owner if it waits on a decision; `cant` if the unit is wrong as written.

# What else there is

Read these when the work reaches them, not up front:

- `docs/factory.md`: the factory spec. Its sections on the oracle (how `just pret-score` scores readability, Metroid held out), resources (RAM, heavy jobs) and memory apply to you.
- `memory/MEMORY.md`: the index of past sessions' notes, one line each (A/B lifts of a lifter change, Emerald debugging, build gotchas). Look there before a long run, and when stuck.
- `memory/emerald-native-route-run.md` and `memory/metroid-native-route-run.md`: how to run each game's native route against a lift, with times and memory. They're gathered next to this file when the card asks for a native route.
- `crates/pret-score/games.toml`: the games pret-score scores; the table below has what sessions looked up in it.
- `just --list`: every recipe. Below are only those a unit uses; a recipe's comment and its binary's `--help` are the reference.
