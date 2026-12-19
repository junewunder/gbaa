# Overseeing a gbaa run

The `wf-overseer` bridge hands this file to the overseer thread with
wfactory's `docs/overseer.md`. Where they differ, this file wins.

- **Lanes:** move them up or down without asking, up to quack's four
  (`docs/machines.md`). `resize` refuses a run started with `--kind`.
- **Requeues and answers:** only when june names them, in her request or
  later in the thread. A stuck unit or an open question otherwise goes to
  her with what you found and your recommendation.
- **Heavy work:** start it as a job (`start_job`, or `gbaa job start`), never
  by hand in the main checkout; the lanes build from it.
