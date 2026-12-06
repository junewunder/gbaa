# Lua scripting, mGBA-compatible

Research for the Lua scripting unit (research/lua-scripting), 2026-10-23:
the owner wanted scripting like mGBA's, ideally running existing mGBA Lua
scripts unchanged. What mGBA's two API versions disagree on, which parts
of the API can't map onto a recompiled build and why, which Lua runtime,
and what a probe that ran real scripts against our runtime showed. The
API as built is `crates/script` (its module doc); what the community's
scripts use is `lua-scripts-survey.md`.

Pointers into other repos are `FILE:LINE` at these commits:

| Repo | Commit |
|---|---|
| mgba-emu/mgba (`master`, 0.11.0-dev) | `fd9dc5c2cbf234365068855851107e762fc6211b` |
| mgba-emu/mgba (tag `0.10.5`, the latest release; `scripts/fetch-mgba.sh`'s pin) | `26b7884bc25a5933960f3cdcd98bac1ae14d42e2` |
| besteon/Ironmon-Tracker (v9.4.0) | `41e671124fbc1e944480adfe62fc62dac26fd5b8` |
| nikouu/mGBA-http | `873c41136e43b6923b2fea9418b5c838e77ab6e9` |

## Two mGBA APIs, and they disagree

The latest release, 0.10.5, has `emu`, `callbacks`, `console`, `socket`
and `C` (its `emu` is `mCore` plus `memory`; `src/core/scripting.c` at
the tag). Breakpoints, watchpoints, sensors, `currentCycle`, `storage`,
`input`, `canvas` and `image` exist only in unreleased 0.11-dev, so the
trackers and bridges don't use them, but the RNG community's PokeLua does.

They disagree on `emu:getGameCode()`: 0.10 returns `"AGB-"` and the four
characters (`AGB-BPEE`, `src/gba/gba.c:778` at the tag); 0.11-dev returns
`BPEE`. Each version's own `pokemon.lua` recognises Emerald only in its
own format: 0.11-dev's finds Emerald by game code (its CRC32 table has no
Emerald (USA)), 0.10.5's by `AGB-BPEE`, and each said "Unknown game!" given
the other's. Follow the release where they differ.

mGBA gives every script `luaL_openlibs`, `io`, `os` and `debug` included
(`src/script/engines/lua.c:420`), and each script its own `_ENV` whose
`require` resolves next to the script (`lua.c:985-1040`). Its `socket` is
written in Lua over a small native `_socket` (the prelude is
`lua.c:67-196`), and a socket with callbacks polls itself from a `frame`
callback (`lua.c:131`).

## What can't map onto a recompiled build, or costs

Recompiled code returns to the dispatcher at the end of each frame, where
the registers are exact and memory is current; mGBA fires `frame` at the
same point. So most of the API runs between frames, outside generated
code. What doesn't:

- **Breakpoints** (`setBreakpoint`): compiled code has no per-instruction
  boundary, and calls between compiled functions are direct Rust calls
  (decision 8), so the dispatcher never sees most addresses. The ways out
  were running in the interpreter while any breakpoint is set (exact,
  about 5.8× slower than compiled, still 3.7× real time on a PC), a check
  at every block start in a second, instrumented build, or leaving them
  out.
- **Watchpoints**: every guest store goes through `Bus::write*`, inlined
  into generated code, so a check there costs a load and branch on every
  store, all the time, unless compiled in only when wanted. Comparing
  watched ranges once a frame is free when no watch is set, but late and
  blind to values that changed back.
- **`keysRead`** fires once a frame, before the pad poll, rather than on
  each `KEYINPUT` read; a game reading keys once a frame (Emerald does)
  sees the same thing.
- **`emu:runFrame`** from a `frame` callback re-enters the run loop (mGBA
  warns against it too).
- **`currentCycle`** mid-frame isn't meaningful.
- **`emu:loadFile` of another ROM**, which is how Ironmon starts each new
  run: a recompiled build runs only the code it was made from
  (`randomized-roms.md`). ROM writes through `cart0` patch code the same
  way.

## The probe

`docs/research/lua-probe/` is a small binary, outside the workspace, that
set mGBA's globals up over our runtime's interpreter, with anything
missing answering nil and counted, so a script runs on and the count shows
how far compatibility goes. Run on Emerald from a title-screen state with
no save:

- **`pokemon.lua`**, 900 frames: every call implemented, no errors; it
  found the game by CRC32 and read the party count each frame.
- **Ironmon tracker v9.4.0**, 900 frames, unchanged: registered seven
  callbacks, made and filled 20 text buffers, read memory 9,708 times.
  Nothing missing, no errors. Its Lua cost 0.1 ms a frame (0.6% of a
  frame). Unasked, it ran `curl` through `os.execute` to check for updates
  (the probe had mGBA's full standard library): the sandboxing question in
  practice. It also runs `os.execute` to list folders, run the
  randomizer's Java jar and open URLs.
- **mGBA-http** was read, not run: it opens a TCP server, and running more
  downloaded code with full OS access wasn't worth it.

## A Lua runtime for Rust

| Runtime | Language | Fits mGBA scripts? | Notes |
|---|---|---|---|
| **mlua** 0.12.2, `lua54` + `vendored` | PUC Lua 5.4, in C | **Yes**: mGBA's default Lua | `vendored` builds Lua from source with `cc`: a C compiler is all it needs, on Linux, macOS and Windows. Measured: cold build 11 s at 6 jobs; ~470 KB of a stripped binary is Lua. Instruction hooks (`set_hook`) for runaway scripts. |
| mlua, `luajit` | Lua 5.1 + extensions | **No**: no integer type or `<<`, `&`, `//` syntax; `pokemon.lua` (77 lines with `<<`, `>>`, `&`, `\|`) doesn't parse | Faster, but scripts spend ~0.1 ms a frame anyway. |
| mlua, `luau` | Roblox's Luau (5.1 dialect) | **No**: same syntax gap, different library | Best sandbox, wrong language. |
| mlua, `lua55` | Lua 5.5 | Mostly | Newer than any mGBA build; 5.4 matches mGBA. |
| piccolo 0.3 | Pure-Rust Lua VM | **No, today** | Its README: "experimental", "still very much WIP", `io`, `os`, `package`, `string`, `table`, `utf8` "missing or very sparsely implemented", slower than PUC Lua. |
| hematita, purua, others | Pure-Rust | No | Toy or unmaintained. |

## Sandboxing

mGBA trusts scripts fully, and Ironmon relies on it (the `curl` update
check, folder listings, the randomizer launch). A sandbox that limits
files to the script's folder and runs nothing outside the game keeps
Ironmon's tracking working but breaks those parts until the script is
given full access; always sandboxed would mean Ironmon's new-run
automation never works. The owner chose sandboxed by default with a
remembered per-script full-access switch (`docs/decisions.md`, 13). A
frozen game is the worst failure on the Deck, so either way an
instruction-count hook stops a callback that runs past about a frame's
budget.

## Sources

- mGBA scripting docs: <https://mgba.io/docs/scripting.html>; the
  announcement: <https://mgba.io/2022/05/29/scripting/>.
- Ironmon tracker: <https://github.com/besteon/Ironmon-Tracker>.
- mGBA-http: <https://github.com/nikouu/mGBA-http>.
- mcp-mgba (a loopback JSON bridge in Lua):
  <https://cdn.jsdelivr.net/npm/mcp-mgba@0.3.3/README.md>.
- mlua: <https://crates.io/crates/mlua> (0.12.2); piccolo:
  <https://github.com/kyren/piccolo> (0.3.3).
