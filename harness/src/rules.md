# Working in gbaa

Read AGENTS.md and the Goal and oracle in docs/factory.md. Judge Emerald's lift against pret's C. Metroid is held out. Score it but never read it while designing a rule. Check docs/decisions.md for settled choices and memory/MEMORY.md for earlier findings.

## Long and heavy runs

- Use start_job for lifts and job for progress. In a session june started, check, native routes, pret-gate and pret-score are jobs too. compare-lift, a job in every session, plays the playthrough cases on Emerald's lift. They wait for memory alongside the lanes. After a lift, `gbaa pret-score --only emerald` takes seconds.
- Keep Bash commands under ten minutes. Never use just capped, gbaa job start, sleep or background Bash jobs. The harness caps memory and handles waits. Don't size the machine with free, ps or journalctl. Never kill a process you didn't start in this session.
- Stay in this tree. Put scratch in out/. Don't enter other checkouts or read their lifts.

## Tools

- Use play with args ["games"] to find starts or [] for help. Branch, trace writes and compare functions before writing a script. Keep game output private.
- lifted_function shows one lifted function beside pret's C. Use it instead of awk. lift_grep finds text in a lift. names resolves addresses and names. disassemble takes a game, address and length. view_image shrinks a PNG.
- Use rust_item before grep and sed ranges to find Rust items under crates/. Read large files by range. lift_bars shows one program's settings in lift-check.toml.
- Use Edit to change files. Run `gbaa --help` for the harness commands.
