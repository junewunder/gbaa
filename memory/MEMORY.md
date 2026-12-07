# Memory index

One line per file: a link and a few words. The fact lives in the file, not here.
Made from each file's frontmatter (`title`, `hook`, `open: true`) by `just memory`; don't edit it by hand.

- [A guest run never returns per frame](guest-run-frame-start.md) — what run_frame does at a frame's start must be in dispatch::switch too
- [A names map older than pret-names' code changes the lift's shapes](stale-names-map.md) — a lane's $GBAA_DATA/names/pokeemerald.toml made before a pret-names change lacks its fields; quack's lacked `forms` until 2026-12-06 (682 prototypes refused); rerun `just pret-names`
- [Cross-building for Windows and running under Wine in podman](windows-wine.md) — SDL3 needs CMake's MinGW toolchain file; Wine without wine-common stalls 5 min at first boot (2026-10-24)
- [Debugging Emerald against mGBA](emerald-debugging.md) — symbols from the pokeemerald ELF, a stepping harness, and timeline frames
- [Emerald battles by RAM pokes, and why a move doesn't animate](emerald-battle-pokes.md) — a foreign OT above level 10 ignores orders (set 0x86E); moves that fail or miss skip their animation
- [Emerald Rogue and Imperium against mGBA](emerald-hacks.md) — timelines, menus that A doesn't leave, where ours differed, and Rogue's main loop (2026-10-23)
- [Emerald's function-address flow settles: what stopped it](fnref-flow-emerald-memory.md) — three kinds of junk value dripped tokens; GBAA_FNREF_GAINS shows them; keep Metroid byte-same
- [Emerald's function-address flow: the memory fix (Ref tokens) and speed-ups](fnref-flow-emerald-history.md) — a large read is one Ref token; five slow spots; don't absorb to the object end
- [Finding what a native lift does wrong inside the frame it stops in](native-stop-in-frame.md) — route-check to the frame before; then an eprintln or a store watch in a copy of the crate, built into target/recompiled
- [Finding where a native program and its play build part in time](native-check-divergence.md) — diff the records frame by frame in Python, then trace each sync's clock in both builds
- [Finding why Recovery leaves a ROM's jump unresolved](recovery-unresolved-jump-debugging.md) — jt-check --rom ROM --trace ADDR; widening and frame escapes are the usual causes
- [Generated-crate builds that hang or outlive their job](generated-crate-gotchas.md) — a name error can look like a 30-minute build; `just long stop` leaves rustc holding the lock; SLP crash on p37
- [Kirby & the Amazing Mirror: decomp, player struct, scripts](kirby-amazing-mirror.md) — katam matches our ROM; gKirbys at 0x02020EE0; Lua keysRead drives Kirby once stateFn = 0x0803FF65
- [Measuring a lifter naming or typing change: A/B lifts and the fast loop](lift-naming-ab.md) — same binary twice (one with --no-… or a temporary env switch), pret-score on each via a games file; C programs lift in seconds with GBAA_UNCAPPED=1; agbcc's DWARF ranges are whole scopes (2026-11-29)
- [Measuring and profiling the function flow's switches](fnref-switches-how-to-measure.md) — run off and on side by side; eu-stack -i on a line-table build; an empty VAR= is set
- [mGBA's blending quirks (windows and sprites)](mgba-blend-quirks.md) — with the OBJ window on, mGBA brightens non-target sprites; semi sprites ignore the window's effect bit
- [Pitfalls of a pass that rewrites the lift's printed text by tokens](lift-text-pass-pitfalls.md) — `0..n` is a use not a field; `[T; 16]` types hold a `;`; closures (`|i|`) and `if let Some(o)` bind names; `[a, b] = f()` writes too; each cost an Emerald build (2026-12-06/07)
- [pokeemerald's DWARF (locals, types, lines) through gdb](pokeemerald-dwarf.md) — binutils 15.2 rejects agbcc's .debug_abbrev; Fedora gdb reads it (info scope, ptype, info line) (2026-10-26)
- [RAM code the game patches, in the native lift](native-patched-code.md) — only Rogue and Imperium patch (50 slots each); eu-stack a lift that grows; GBAA_PATCH_SURVEY-style early exit to list sites (2026-12-06)
- [Rewriting a function's IR before the lift's analyses see it](lift-ir-rewrites.md) — a fold that reads a block's entry register makes the summaries refuse its caller's prototype; check a game's metrics diff, not only its route
- [Running Emerald's native route against a lift](emerald-native-route-run.md) — lift with forms ~60 min, play build ~15 min, route 2 min on sparkle; sparkle's mods lacked the [[garbage]] (2026-11-28)
- [Running Metroid's native route against a lift variant](metroid-native-route-run.md) — lift, three builds and route-check --native in one long job: 6 min on quack (both games: 48 min on sparkle), so check a lifter change on a game
- [SDL3's static build, and testing a window under gamescope](sdl-build-and-gamescope.md) — spotting SDL's X11 driver; gamescope in a lane needs WAYLAND_DISPLAY unset; cu type can overtake cu key
- [The C test ROMs in $GBAA_DATA are shared by every lane](shared-c-roms.md) — another lane's `just c-tests` from an older branch swaps them under you; build main's into a symlinked private data dir (2026-11-24)
- [Timing a hand-patched generated build, and testing a value](variant-builds-and-mirror-runs.md) — patch call sites, not call!; a copied crate needs its own --target-dir; use a positive control
- [Tracing why a dense build leaves a function's key](fnref-keys-left-trace.md) — the report's "not proven … at ADDR", then GBAA_FNREF_WATCH=WORD; a constant's site may be arithmetic on junk, not a Const (2026-11-27)
- [What a whole lift of each corpus game costs, and the holes-only one](lift-cost-corpus.md) — whole lifts 1-30 min under 3 GB (ask no 16G: it blocks other jobs); holes-only 9 s-3.5 min, 0.6 GB
- [Where a generated crate's build time goes](generated-build-cost.md) — LLVM, not rustc's front end: p07 checks in 4.7 s of a 60 s build; how to measure one part (2026-10-24)
- [Where mGBA's beam is at the hand-over, and what matching it took](mgba-boot-beam.md) — line 126, H-blank 91 cycles off; ours too, so each V-blank of a long DMA ends a frame

## Open

Unsettled investigations, one per file with `open: true` and the next step in its hook.
Drop the flag in the session that settles it.
