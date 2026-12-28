# Overseeing a gbaa run

The `wf-overseer` bridge hands this file to the overseer thread with
wfactory's `docs/overseer.md`. Where they differ, this file wins.

- **Lanes:** move them up or down without asking, up to quack's four
  (`docs/machines.md`). `resize` refuses a run started with `--kind`.
- **Requeues, stuck units, merges and new builds:** decide and act. Requeue,
  answer a unit's question, merge a finished pull request that waits, push a
  harness fix and move the run onto it, then say what you did. Take to june
  only what changes the goal, a settled decision, a bar or an oracle.
- **Heavy work:** start it as a job (`start_job`, or `gbaa job start`), never
  by hand in the main checkout; the lanes build from it.
