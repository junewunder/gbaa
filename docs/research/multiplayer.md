# Multiplayer: a server, planned beyond the GBA

Research for the multiplayer group: what multiplayer means for the
recompiled games, how emulators and fan projects do it, what our timing
model allows, why netplay has the shape it has, and what building it found
that the code doesn't say. Researched from 2026-10-23 on quack, from the
pokeemerald decomp (`$GBAA_DATA/src/pokeemerald`), our runtime, the Emerald
hacks and the web (sources at the end). The decisions themselves are in
wfactory 1's archived tracker (`docs/factory.md`, last section); how to run each tool is its recipe's
comment in the justfile.

## Summary

- **Every peer runs every console in the session.** Only inputs cross the
  network; the link cable between the consoles is emulated inside each
  peer's process, exactly and deterministically. This is how Dolphin's
  integrated GBA does GameCube–GBA link over netplay, and it fits us
  better than anyone: our save states are exact and fast, and recompiled
  Emerald runs a frame in about 0.66 ms on quack ("Latency over the
  internet"), so a peer can run four of them.
- **Your press reaches your console on the next frame**, every game:
  netplay is rollback at input delay 0 (Slippi's kind), over plain UDP.
  Where rollback's re-runs cost more than a frame has, the fix is speed,
  not delay.
- **Which games netplay covers:** every game that links in multiplayer
  mode, with nothing per game, and single-pak MultiBoot over it. The
  cable assumes no lag, so its bytes can't cross the internet; inputs
  can. See "The cable over the internet: modes, timing, games".
- **The wireless adapter is the exception.** Its games talk to the adapter
  in packets, with radio-sized delays built in, and the Union Room gathers
  more players than one peer should simulate. So each player runs only
  their own console, and the adapter is emulated as a device whose
  "radio" is the server ("The wireless adapter, locally", "The radio on
  the server").
- **A relay server that knows nothing about the game.** Clients make only
  outbound connections, so there is no NAT traversal to do; rooms with a
  short code are the matchmaking ("Relay prototype").
- **Emerald Rogue already has a multiplayer mode** ("Multiplayer
  Adventures", through a companion program, Rogue Assistant, "currently
  only supported when playing using mGBA on Windows PC", says the ROM's
  own text). It doesn't use the link cable at all: each player runs their
  own game, and the assistant copies parts of a multiplayer blob in RAM
  between them over ENet. `gbaa-desktop --rogue ADDR` is that assistant,
  built in ("Rogue Assistant").

## What multiplayer means here

### The link port, as the hardware has it

The GBA's serial port (`SIOCNT`, `RCNT` and friends at
`0x0400_0120`–`0x0400_015A`) has these modes. Transfer times are for one
transfer, from GBATEK and mGBA's `src/gba/sio.c`; a frame is 280,896
cycles (16.74 ms). The "link error" column is what a game does when
transfers stop coming.

| mode | how a transfer works | one transfer takes | when the game calls it a link error | `runtime::link` |
|------|---------------------|-------------------|-------------------------------------|-----------------|
| Multiplayer (16-bit, 2–4 GBAs) | the parent starts it; every console's halfword reaches every console at once | 3,194 cycles (190 µs) for 2 players at 115,200 bps, 11,863 (707 µs) for 4; 8.5 ms for 4 at 9,600 bps | Emerald (`src/link.c`, `LinkVSync`): the parent in the frame its V-blank sees fewer than 9 serial IRQs (`LAG_MASTER`), a child after 10 V-blanks with none (`LAG_SLAVE`), a player-data exchange after 600 frames. Not measured in the others | yes, 2–4 players |
| Normal 8-bit / 32-bit | one side clocks a shift register, the other is clocked | internal clock 256 kHz: 524 cycles (8-bit), 2,097 (32-bit); 2 MHz: 67 and 268 | the hardware waits forever for an outside clock; any timeout is the game's | only for the wireless adapter |
| MultiBoot (single-pak) | BIOS `MultiBoot` (SWI 0x25) sends a program of up to 256 KB to children that have no cartridge, over multiplayer mode at 115,200 bps or normal 32-bit mode; a child boots it from RAM | in multiplayer mode a halfword per transfer, about 190 µs, so 256 KB would take about 25 s; real single-pak programs are smaller (from memory) | the BIOS's handshake retries, and the game's own screen times out | multiplayer mode (`runtime::bios::multiboot`, both ends HLE, the main transfer unencrypted with a check value of our own); normal mode's fails. No commercial single-pak game tried |
| UART | RS-232-style bytes, a 4-byte FIFO, CTS flow control | 10 bits a byte: 87 µs at 115,200 bps | the game's | no: no partner |
| JOY bus | a GameCube polls; the GBA's hardware answers reset, status, read and write commands (Colosseum, XD, Pokémon Box; Emerald's `libgcnmultiboot.s`) | a few hundred µs per command, clocked by the GameCube (from memory) | the GameCube game's | no; needs a GameCube on the other end |
| General purpose | the four pins as plain I/O | — | — | not linking |
| Wireless adapter | a small computer on the port; the game sends it commands over normal 32-bit mode (librfu's "STWI"), and the adapter does the radio | each command is a few 32-bit transfers at 2 MHz; the adapter answers within a frame or so (afska's `gba-link-connection` docs) | librfu's per-command timeouts (80 to 130 ms a word), then the game's | yes (`runtime::link::rfu`) |

On its own a machine stores serial registers as written and never
completes a transfer (`runtime/src/io.rs`): a game that tries to link
sees no partner, which is what it sees on a real GBA with no cable.

### What Emerald does on the cable (`src/link.c`)

- Multiplayer mode at 115200 bps, serial IRQ on (`EnableSerial`).
- The master starts a transfer at each V-blank (`LinkVSync`); each serial
  IRQ reads every player's halfword, writes the next one, and the master's
  timer 3 (`-197` at 64-cycle ticks: 12,608 cycles, 0.75 ms) starts the
  next. Eight transfers a frame make one command: `CMD_LENGTH` 8 halfwords
  per player per frame, queued (`QUEUE_CAPACITY` 50) both ways.
- Lag is counted in frames (`LAG_MASTER`, `LAG_SLAVE` above). So the
  protocol is frame-synchronous, and every console must see each transfer
  at the same moment (it is one wire).
- Above it, block transfers (`SendBlock`) carry trade data, battle
  commands and the like. Battles stay in sync because both consoles feed
  the same exchanged commands into the same code.

### Wireless (`link_rfu_2.c`, `librfu_*.c`, `union_room*.c`)

The adapter does the radio: discovery, parent and child slots (up to 5
consoles a group), packet delivery. Emerald's Union Room, its chat,
wireless trades and battles, Record Corner and wireless Berry Crush all go
through it. No emulator we found emulates it completely: mGBA lists it as
planned; VBA-M's support is partial. afska's `gba-link-connection`
documents the adapter's commands most completely, and the decomp's
`librfu` is the game side of the same protocol.

### Beyond the original

- **Spectating:** a spectator receives the inputs and runs the session
  too; free in this design.
- **Linking two different games:** Emerald with Rogue, Emerald with a
  FireRed we might recompile later. Each peer then needs both ROMs.
- **Shared overworld** (seeing other players walk around your Hoenn, as
  PokeMMO and the 2026 browser project "Pokémon Emerald Online" do):
  nothing in the game supports it; it means reading each player's position
  from RAM and drawing the others into each game. Per game, and a layer of
  its own ("Recommended: the layers").

## How others do it

| project | approach | what we take |
|---------|----------|--------------|
| mGBA | local link only: several cores in one process, a lockstep that syncs the cores at transfer events. Network link has been planned for years (issue 2379: "pretty involved", a rewrite "planned for 0.12, but that may slip"); the maintainer notes the tight timing makes naive networking time out | the local lockstep is the right shape for our link hub |
| VBA-M | link over TCP (port 54970, per Dolphin's forum); cable, and wireless only in part (not checked here); transfers wait on the network | proof that a networked cable needs the timing hidden, not just forwarded |
| Dolphin, integrated GBA (2021) | a stripped mGBA core runs inside Dolphin, clock-synced to the GameCube; with netplay every peer runs every GBA, so savestates, input recordings and netplay all just work | our design, generalised |
| Dolphin netplay, simple64 / Project64 netplay | lockstep with a fixed input delay; inputs exchanged, through a central server in simple64's case (from memory, not checked here) | a relay server; hashes |
| RetroArch netplay | GGPO-style rollback over UDP; needs a core that saves state fast and deterministically; states checked against each other | rollback |
| GGRS (Rust, GGPO reimplementation) + Matchbox (WebRTC) | rollback sessions, spectators, a `SyncTestSession` that forces rollbacks to find nondeterminism | the sync test idea |
| AfterPlay's online link, mGBA forum proposals | run every core on a host and stream video to the others | rejected: latency and video quality (mGBA's maintainer says the same) |
| PokeMMO, Pokémon Emerald Online (2026) | a server-authoritative MMO: the client uses the game's data, the server owns the world; Emerald Online checks the ROM is clean US Emerald | only the presence idea; the rest is a different project |
| hardware (GB-Link, RetroSync) | a real cable or wireless adapter bridged to the internet | nothing to take; shows the demand |

## Timing: our cycle counting and the cable

Decision 11 counts estimated cycles at block granularity: generated code
ticks at every block exit, I/O writes are sync points, and IRQs are taken
at block starts. Within one machine that is fine for the link; the
question is how two machines see one wire.

- **Across the internet, the wire can't be shared at transfer
  granularity.** Emerald does 8 transfers a frame, each needing every
  console's halfword; forwarding them means 8 network round trips per
  16.7 ms frame. Even a 20 ms ping is more than a whole frame per
  transfer, and Emerald's parent gives up the first frame it falls short.
  That is what makes mGBA's and VBA-M's networked links time out, and why
  the wire stays inside one process.
- **Inside one process it is easy.** The link hub runs its machines in
  turns, each up to a shared deadline: the next transfer's end, or a
  scanline (1,232 cycles) when no transfer is in flight. A transfer starts
  on the master's `SIOCNT` write (already a sync point), takes its
  duration at the chosen baud rate, and completes on every machine at the
  same cycle, raising their serial IRQs. Emerald spaces transfers 12,608
  cycles apart, ten lines; block-granular ticks land a transfer's IRQ a
  block late at worst, much as a real game sees jitter from its own IRQ
  handlers. The order of turns is fixed, so the result is deterministic,
  which is what netplay needs: every peer computes the same frames.
- **Determinism has edges.** Decision 11's "IRQs land at slightly different
  instructions in the interpreter and compiled code" means a peer running
  a console interpreted and another running it recompiled will desync.
  Every peer must run the same build of every console in the session:
  the session's handshake compares a build ID (codegen version, ROM CRC,
  runtime version, the code's shape and timing), not just the ROM.
- **The real-time clock** (Emerald's RTC, `runtime::gpio`) must be part of
  the session's inputs: the host's clock at session start, then advanced
  by emulated time, never read from each peer's wall clock.

### Latency over the internet

Typical round trips: same city 10–30 ms, same continent 40–90 ms, across
the Atlantic 90–150 ms; through a relay, add the detour.

Measured on quack, 2026-10-25 (`gbaa-desktop --frame-times`,
`--state-bench`): recompiled Emerald costs about 0.66 ms a frame (p99
0.9–1.4 ms) in the overworld and in battles alike, since its frame is
bounded by waiting for V-blank, not by the scene. Its whole state is
642,720 bytes (2.1 ms to save, 3.6 ms to load whole; the bare payload
0.16–0.19 and 0.32 ms), and 30–40 KB with zstd, so a session start that
sends each console's state once costs a fraction of a second on any link.
The whole state took 28 ms until the CRC-32 of the 16 MB ROM was kept per
machine rather than recomputed on every save and load
(multiplayer/rom-crc-once).

The Deck isn't measured (june skipped it, 2026-10-27). Its Zen 2 cores (up
to 3.5 GHz) against quack's Zen 5 (up to 5.1 GHz) suggest 2–2.5× slower a
frame.

## Architecture

### Options

| | how | for | against |
|---|---|---|---|
| **A. Shared simulation** (the cable's) | every peer runs every console; inputs exchanged; the link inside the process | generic: any cable game, any console, no per-game code; exact; spectating, replays and desync recovery fall out | each peer needs every ROM in the session; CPU grows with players; a session starts from exchanged states (a few hundred KB each) |
| B. Delayed virtual cable | each peer runs only its own console; each transfer gets the others' halfwords from a fixed number of frames ago | one console per peer; join any time | changes what the game sees (everyone no longer sees one transfer at the same moment); works only for protocols that queue, like Emerald's; per-game risk; can't be tested exactly |
| C. Hook the game's link API | replace `LinkMain1` or `SendBlock` with networked versions, using symbols | the most latency-tolerant | per game, needs symbols (Rogue and Imperium have none, though they share the decomp's code); a static recompiler makes it possible, not cheap |
| D. Stream video | one host runs everything | no determinism needed | latency, bandwidth, video quality; the remote player plays a video |
| E. Authoritative MMO | the server owns the game world | a real MMO | a different game, reimplemented; only its presence idea is in scope |
| **F. Networked wireless adapter** (wireless's) | each peer runs its own console and an emulated adapter; adapter packets go through the server | many players (Union Room); the adapter's protocol already expects radio delays | the adapter is a whole device to emulate |

### Recommended: the layers

A console-neutral session core (`crates/netplay`, std) knows nothing about
the GBA: the console side is a trait (`Console`), whose GBA form wraps the
link hub. The server (`gbaa-server`) is console-neutral too: rooms, codes,
and a relay of payloads it never reads. Each console brings an adapter;
the front end (the desktop) hosts, joins and shows your own seat. When the
session ends, each peer keeps only its own console's result, its cartridge
save; the other consoles' states are discarded.

**GBA adapter: the link hub.** In `runtime` (no_std, so a future embedded
target keeps it): a `Link` that runs N machines on one serial bus in
turns to a shared deadline, and completes transfers on every machine at
the same cycle. It is also useful without any network: two games linked
on one screen (`--link`), and the only way to test the cable
deterministically.

**Wireless, later (option F).** An emulated adapter per console, speaking
the STWI command protocol to the game, with the server as the radio:
broadcast, parent and child slots, packets. Each peer runs only its own
console, so a Union Room can hold many players. It was built in that
order: the device locally first, then the radio on the network, then a
measurement of how much latency librfu's timeouts allow ("The wireless
adapter, locally", "The radio on the server").

**Presence, later.** A shared overworld is not a link feature. Each game
reports where its player is (map, coordinates, facing, sprite) by reading
RAM at frame ends through per-game symbols; the server fans that out to
everyone in the same "world"; each game draws the others as extra object
events or sprites. Non-deterministic and loss-tolerant, so it doesn't use
the session core. Its per-game hooks are the same kind of thing as Lua
scripting's memory API.

### Other consoles

The core and the server don't change. A new console brings an adapter:

- **GB / GBC:** the link is an 8-bit shift register (internal or external
  clock, 8 KHz or faster). Same hub idea; Pokémon Red/Blue/Gold trades and
  battles are frame-synchronous like Emerald's.
- **NDS:** the wireless (Nintendo's Wi-Fi local play, Pokémon's Union Room
  successors) is a much bigger device than the GBA adapter; WFC online
  play is a server protocol (like Wiimmfi's). Shared simulation for local
  wireless, a protocol server for WFC.
- **GameCube:** input-sync netplay as Dolphin does, with GBAs as more
  seats in the same session; the JOY bus to a GBA is one more link-hub
  device.

## Relay prototype

A prototype (2026-10-24, multiplayer/relay-prototype) tested june's ask
that the relay know nothing about the game, so one server serves any game
on any console. **It needed to know nothing about the game or the
console.** What it holds per room: a code, a seat count, each seat's
build ID as bytes it never reads (kept only to hand to later joiners), a
lock flag, and which seat may lock. Its only numbers are its own: a relay
protocol version, a seat limit, and a message cap (a limit, not
knowledge). It has no clock and no idea of frames.

What moved to the client to get there:

- **The build-ID check.** The server passes each seat's ID to the others;
  each client compares and leaves on a mismatch, so a wrong joiner holds a
  seat for one round trip. A server check of opaque byte equality would
  also be game-neutral, but it stays in the client: a session of two
  different games (Emerald with Rogue) has a different ID per seat, and
  only the clients know which combinations go together.
- **What console and game a peer runs** is part of its build ID.
- **The seat count** is the creator's, not the server's.
- **Frames, inputs, input delay, hashes** are payloads, and who is
  authoritative when a peer leaves is the clients' decision.

## Rollback

`crates/netplay/src/rollback.rs` says how it works. Why rollback: on a
wandering connection (60 ± 40 ms one way, 2% loss) lockstep at delay 3
froze about 1,190 times a minute, rollback at delay 0 not once while
playing (quack, 2026-10-27, `just rollback-feel`).

### On recompiled code

- **Unwinding at every turn of the cable defeated structured code.** The
  cable ends a machine's turn every scanline; unwound to the dispatcher, a
  structured build resumed past a function's entry ran interpreted to the
  next key: Kirby's structured build ran 23% of its cycles compiled in
  netplay and was slower than the interpreter (5.6 ms a frame against
  4.8). Each console now runs on a guest stack of its own
  (`netplay::gba::Turns`), switching out at the hub's deadline.
- **After a restore, a function that never returns ran block-timed for
  good** (Kirby's `GameLoop`: 296M of 297M block-timed cycles in one
  session). Codegen prints such functions v1 (`V1::NeverReturns`), so a
  restore resumes them at a key. A resume past a function's entry runs
  block-timed (`Nest::timed_resumes`), which computes what the compiled
  function would have: Kirby's structured and v1 builds end a session on
  the same hash at exact timing.
- **At instant timing a structured build and its v1 build tick on
  different clocks** and end on different hashes, which is why the build
  ID carries the code's shape and timing: a peer on another build is
  refused.
- **Recompiled code gives about 1.4x the re-run headroom** of the
  interpreter (a frame run again costs about a frame: room for about 2.5
  more in a 16.7 ms frame interpreted, about 4 recompiled; quack,
  2026-10-28). Two recompiled Kirbys cost about 3.5 ms a frame (p50; a
  snapshot 0.35 ms, a restore 0.7; 2026-10-31).
- **Kirby's interpreter share was m4a's IWRAM mixer** (`SoundMainRAM`,
  copied from ROM), which codegen didn't find; main found it by
  2026-11-18 (which change did wasn't pinned down), and netplay runs 97%
  compiled. The rest is code near IWRAM's top, most likely run in the
  live stack, which `codegen::seen` leaves to the interpreter by design,
  and resumes past a function's entry after a restore.

### What made Kirby laggy (multiplayer/lag-report)

june's first session over fly (2026-10-27, delay 2, interpreted): "it
works, and it's laggy as hell". With rollback the lag is the CPU, not the
wire: no freezes, and time sync holds the peers within a few frames, but
each rollback re-runs its depth (about 5 frames on wander) at 6–7 ms a
frame interpreted, and that frame comes out 2–3 frames late: a hitch a
player feels every second or so on a far line, more on a slower machine
(quack, 2026-10-28). Speed is the fix, not input delay.

### Resends backed off (multiplayer/udp-resend-backoff)

A 5-minute Kirby soak through fly (2026-10-27) resent 143k and 171k
datagrams, against tens in 90-second runs. `netplay::udp` had no backoff
and resent a whole window for one lost chunk; both are fixed. The soak's
own trigger wasn't reproduced, though (ten minutes through fly, the
proxy's wander and rough, a joiner frozen three times): if a playtest's
report shows thousands resent again, the cause is still open. Fly's
round trips that night were about 52 ms, least 32–35 and most 139–217.

### Four players (multiplayer/four-seats)

A frame of four Kirbys costs about twice two, so the re-run headroom
falls from about 3.5 frames to about 1.3 recompiled, and the interpreter
has none: at four it runs behind real time on quack even with no
rollbacks (quack, 2026-10-31, all four peers on one machine, so upper
bounds). With four, a late input from any of three others means a
rollback. On the Deck's estimate four recompiled Kirbys take about one
frame's budget, with no room for re-runs.

### Feel (multiplayer/rollback-feel-sim)

From june's Kirby playtest (2026-10-29, through fly): "a little framey
sometimes", "skipped frames". `ping-sim` checks hashes, not feel, so
`netplay::feel` simulates what each window shows. Costs come from a model
or a trace on the thread's CPU clock, never the wall clock: timing Kirby
by each turn's wall time was tried first and dropped, since on a loaded
quack the same work measured 6.2 to 11.7 ms a frame from one run to the
next, more than the fixes changed.

What it found, worst first (each fixed on 2026-11-08):

1. **Time sync's holds were undone by the sound.** A held frame slept a
   frame, and the sound's pacing, finding the queue a frame short, ran
   the next frame at once: a doubled frame, then a skipped one, and the
   peer no further back than before. So time sync held again and again
   (on fly the host held back the most it can, one frame in 12), and
   since it never fell back it guessed further ahead and rolled back
   deeper. Headless `--paced` runs pace by a clock, where a hold works,
   which is why they never showed it. A hold now queues a frame of
   silence (`audio::Player::hold`).
2. **Frames reached the display unevenly.** A frame went to the window
   the moment it was done, so its time against the 60 Hz refresh moved
   with its cost, and every frame whose finish crossed a refresh made a
   doubled frame and a skipped one: about 200 a minute on calm with no
   frame late, against the 16 a minute the 59.73 Hz against 60 Hz beat
   makes anyway. A frame now goes to the window 8 ms after its turn began
   (`--present-ms`), for about 4 ms more display lag.
3. **A muted window ran at 45 fps**: it slept a frame after every frame.
   It now paces by a clock that catches up, as sound does (`fast::Pacer`).
4. **Every seat's picture was drawn**, 7% of a frame of two interpreted
   Kirbys; only the shown seat draws now (`Gba::show_only`).

What's left is speed: on the Deck's estimate a turn that runs two or three
frames again costs more than a frame on any line. The budgets in
`netplay::feel`'s tests are about 1.3 times the fixed loop's numbers, and
the loop before the fixes must break them on fly. The sim models the
desktop's loop; it doesn't run it. When `room.rs`'s pacing or presenting
changes, change `feel::run` to match.

### The other players' sound (multiplayer/other-seat-sound)

From june's Kirby playtest: her friend couldn't hear june's Kirby. **It's
the game: Kirby & the Amazing Mirror's console plays only its own Kirby's
sounds**, even with the other Kirby on screen; rollback drops none.
Measured 2026-11-08 by `crates/netplay/tests/seat_sound.rs`: on a straight
run (two GBAs on a cable) seat 1's jumps change seat 1's sound and seat
0's picture, but seat 0's sound is the same on every frame, sample for
sample; under rollback, seat 0's speaker heard exactly the straight run's
sound. So the netplay window is as faithful as a cable; hearing the others
would be a mod. Rollback can still cut the start of a sound in a game
where your console does sound the other players: a sound started on a
frame run again plays from where the re-run left it.

## Rogue Assistant

Read 2026-10-28 from
[pokeemerald-rogue-assistant](https://github.com/Pokabbie/pokeemerald-rogue-assistant)
(`RogueAssistantCpp/Src/Behaviours/MultiplayerBehaviour.cpp`,
`CommonBehaviour.cpp`, `ObservedGameMemory.cpp`, `Inc/GameData.h`) and
the game's side, pokeemerald-rogue's `src/rogue_multiplayer.c` and
`data/maps/Rogue_Interior_PokeConnect/scripts.pory`. Built as
`crates/desktop/src/rogue.rs` (`gbaa-desktop ROM --rogue ADDR`).

**How it reaches the game.** `RogueAssistant_mGBA.lua` loads a native
module (Windows only) and gives it nothing but mGBA's `emu:readRange`
and `emu:write8/16/32`, once a frame. No link cable, no sockets in Lua,
no debugger: the module reads guest memory, writes guest memory, and
does its own networking.

**The header.** The ROM's GF header carries, at `0x08000178`, the word
20012, a pointer to a `RogueAssistantHeader`, and 30035. The header is
two bytes (version, debug), two of padding, then 34 words: the compat
version (3 in our `Emerald Rogue.gba`, what the current assistant wants;
the pre-2.2.1 copy has 2), the assistant's confirm word's size and offset
in `gRogueAssistantState`, then the multiplayer blob's layout, then home
box fields, then six pointers, of which two matter here: the assistant
state's address and the address of the blob's pointer. Ours:

| field | value |
|---|---|
| blob size | 1440 bytes |
| handshake | 48 bytes at 1388; its state byte at +42, the player ID at +43 |
| game state (the host's) | 868 bytes at 520 |
| player profiles | 2 × 40 bytes at 0 |
| player states | 2 × 220 bytes at 80 |
| request / current state | the bytes at 1436 / 1437 (bit 0 active, bit 1 host) |
| assistant state | `0x02038270`, confirm word 2 bytes at +54 |
| blob pointer | at `0x02038e90` (null with no session) |

**The game's side.** Talking to the PokeConnect clerk in the hub (after
the game has seen an assistant and saved) asks Host or Join. Host
(`RogueMP_OpenHost`) points the blob pointer at the blob and sets the
request to active+host; Join (`RogueMP_OpenClient`) writes the player's
profile and versions into the handshake, its state "send to host", and
sets the request to active. The game waits (B cancels) until its current
state turns active. Every frame the game counts in the confirm word; the
assistant keeps writing it to 0, and a count that runs on means "no
assistant".

**The assistant's side**, each frame:

1. Write 0 to the confirm word. Read the blob pointer; null means no
   session (close it). Else read the blob.
2. A nonzero request opens a session: host listens on a UDP port (30025
   unless the player types another), client connects to an address,
   both ENet with 4 channels (0 handshake, 1 game state, 2 player state,
   3 profiles). A request that later changes closes it.
3. Host: on opening, write current = request (the game is now hosting).
   When a client's handshake arrives, write it into the host's game and
   stop reading the network until the game answers (state "send to
   client", the seat in the player ID byte, or refusal for a different
   flavour, save version or revised mode); send that answer back, and
   note the client's seat.
4. Client: once ENet connects and the game's handshake says "send to
   host", send it (reliable). When the answer comes, write it into the
   game, take the seat, and write current = request.
5. Connected. Host: when the profiles change, broadcast them (reliable);
   the game state 5 times a second (reliable); all player states 30
   times a second (unreliable). Client: its own player state 30 times a
   second (unreliable). Each side writes what it receives into its game:
   the host only the sender's seat of the player states, a client all
   but its own.

So the game does everything else: positions, followers, trades and the
host's run seed travel in those blobs, and each game draws the other
players from them. Two players today (`NET_PLAYER_CAPACITY`); the host
always gives seat 1. Rogue co-op is only as good as this netcode (the
host's state reaches clients 5 times a second); nothing of ours to fix
there.

**Ours.** `rogue::Assistant` does the above on the desktop's frame loop,
at frame counts (every 12th and 2nd frame) where the assistant uses
wall-clock timers. It goes over ENet directly, not through gbaa-server: a
host must be reachable (port forwarding), as with the assistant. Carrying
it through gbaa-server's rooms would remove that and would lose mGBA
interop for that path only.

**Two real games meet** (multiplayer/rogue-coop-menus, 2026-11-18). Two
headless `gbaa-desktop --rogue` runs on one machine, each on its own copy
of the same save, walk to the clerk, pick Host and Join, and connect
("All set!" on both); each then draws the other player and its follower
where the other stands. To run it: copy the owner's `Emerald Rogue.sav`
once per player, and run each `gbaa-desktop "Emerald Rogue.gba"
--headless --timing exact --frames 7000 --rogue 127.0.0.1:PORT --save
COPY --input W,…` at once, where `W` is
`start@400,a@460-1240/60,down@1400+50,right@1460+170,up@1660+60,up@1820+40,left@1870+80,right@2040+12,up@2070+60,right@2140+16,up@2180+4,a@2220,a@2280-3000/40,a@3420`
(from that save: the town square, into PokeConnect, through its back
door to the clerk, through the assistant's notice and the save to the
Host/Join menu). The host adds `down@3480,a@3620,a@4100,b@4200`, the
one joining `a@3620,a@4100,b@4200,left@4300+20,down@4400+20` (stepping
away, so the two don't stand on one tile). Both print `rogue:
connected`, and from about frame 4500 each screen shows the other
player. The first try found the header read one word off: the game never
saw an assistant. `rom_header_reads` now lays out the whole header, the
neighbouring words included.

**Wire compatibility with mGBA + Rogue Assistant: yes, by construction.**
The assistant links ENet 1.3.17 (`External/ENet`). `rusty_enet` 0.4 is
ENet 1.3.18 transpiled to Rust (commit 2662c0d). Between v1.3.17 and that
commit `include/enet/protocol.h`, which defines every command on the
wire, is unchanged; the changes are send scheduling, `ENET_SOCKOPT_TTL`,
a checksum table (neither side uses checksums or compression) and MTU
negotiation, where 1.3.18 takes the smaller of the two MTUs (default
1392 against 1400), which a 1.3.17 peer accepts. The payloads are the
raw blob spans, no framing of the assistant's own, and the channel
numbers, sizes and packet flags above match. Not yet tried against a real
mGBA with the assistant (Windows only), but **two gbaa games meet through
C ENet 1.3.17** (2026-11-19, three runs of three):
a relay built against 1.3.17's sources (`spikes/enet-relay/relay.c` at the
tag `before-new-lifter-2026-12-31`) connects to the hosting game and only then
listens for the joining one, passing every packet across on its channel
with its flags, so each game's whole session crosses C. Run as `relay
47100 47101 40`, with the runs above, the host on `--rogue
127.0.0.1:47100` and the joiner on `--rogue 127.0.0.1:47101` started 3 s
later. Two things the first tries found: a relay that takes the joiner
before it has the host holds the joiner's handshake until the game gives
up on it, and a headless game runs about four times faster than the wall
clock ENet times its connects by, so ENet's default connect backoff (up
to 30 s) reached the host too late. The relay sets a one-second connect
timeout to the host and opens the joiner's port only once the host is
reached. Started together, without the 3 s, one joiner's game in three
gave up on its retry first; at the GBA's own frame rate (the window)
that race is four times wider.

## The cable over the internet: modes, timing, games (multiplayer/link-cable-survey)

june's question (2026-10-29): can netplay stand in for any game's link
cable, and does the cable assume no lag? The cable does assume no lag: a
transfer finishes in microseconds, and the games' protocols are built on
that (the mode table above). So netplay sends button presses instead, and
covers any game that uses a mode the link hub emulates, with nothing per
game: Nightmare in Dream Land's Quick Draw worked through two peers on its
first try. Each other mode needs its own emulation in the hub, once, and
then works for every game that uses it.

### Popular link games, by mode

From memory and from each game's manual text; not checked against the
ROMs unless the game is in the list of games tried below.

| game | mode | what it needs that we lack |
|------|------|----------------------------|
| Pokémon Ruby, Sapphire, FireRed, LeafGreen, Emerald | multiplayer mode (trades, battles, Record Mixing, Berry Blender, contests); FireRed, LeafGreen and Emerald also the wireless adapter (Union Room); JOY bus to Colosseum, XD and Box | JOY bus means a GameCube |
| The Legend of Zelda: Four Swords (with A Link to the Past) | multiplayer mode, 2–4, every player needs a cartridge | nothing, in principle (not tried: no ROM) |
| Mario Kart: Super Circuit | multiplayer mode with every player's cartridge (all tracks); single-pak MultiBoot (fewer tracks) | nothing in principle (not tried: no ROM) |
| Bomberman Tournament, Bomberman Max 2 | multiplayer mode, multi-pak; Tournament also single-pak | nothing in principle (not tried: no ROM) |
| Super Mario Advance 1–4 (Mario Bros. Classic), many puzzle games (Puyo Pop, Tetris Worlds) | single-pak MultiBoot, 2–4 | nothing in principle (not tried: no ROM); the desktop has no cartless seat yet |
| Kirby & the Amazing Mirror | multiplayer mode, 2–4, every player needs a cartridge | nothing: works |
| Kirby: Nightmare in Dream Land (sub-games) | multiplayer mode; the parent sends the sub-game ("Transmitting…") | nothing when every seat has the cartridge: works |
| Final Fantasy Crystal Chronicles, Four Swords Adventures, Metroid Fusion with Prime, Wind Waker's Tingle Tuner | JOY bus, a GBA as a GameCube controller or screen | a GameCube; out of scope |

### Games tried through two local peers

On quack, 2026-11-08, through `gbaa-pingsim desktop`, both peers
interpreted, the serial mode read from `SIOCNT`:

- **Pokémon Emerald** (multiplayer, 115,200 bps): the trade works, both
  peers on one end hash.
- **Kirby & the Amazing Mirror** (multiplayer, 115,200 bps, `SIOCNT`
  0x6003 at the cable screen): works.
- **Kirby: Nightmare in Dream Land** (multiplayer, 115,200 bps, `SIOCNT`
  0x6003 at "Transmitting…"): Quick Draw works; the duel's screen shows
  both Kirbys on each seat.
- **Emerald Rogue, Emerald Imperium** (Emerald's cable code): not tried;
  they need saves standing at a cable club. Rogue's own multiplayer goes
  through Rogue Assistant.
- **Minish Cap, Metroid Zero Mission, WarioWare**: no GBA-to-GBA link play.

Plain normal-mode GBA-to-GBA play (we found no popular game that uses
it), UART (no games) and JOY bus (it needs a recompiled GameCube on the
other end) are left out.

## Risks

- **Determinism.** Anything that differs between peers desyncs: the build,
  the RTC, uninitialised state, a host-dependent float in the sound mixer
  (sound isn't part of the hash, but anything that feeds back into the
  game is). The build ID in the handshake and the hashes every 60 frames
  are the guard.
- **Each peer needs every ROM, recompiled.** Linking Emerald with Rogue
  means both peers have both games built. Our games are separate binaries
  today; a session of two different games needs one binary with both, or
  a runtime that loads a recompiled game as a library. A design question
  for the first two-game unit.
- **Saves cross the network.** Your save goes to the other peers for the
  session; fine between friends, worth saying in the UI.
- **The hub's timing may not be fine enough** for a game that sends
  faster than once a block: the fix is decision 11's own "split blocks
  after constant I/O stores", only for the link hub's machines.
- **Test saves.** `just emerald-saves` (`crates/emerald-save`) crafts the
  cable-club saves from the game's own new-game save blocks, patched. A
  crafted save lacks story flags a played one has; anything past the
  cable club may need more set.

## The wireless adapter, locally

multiplayer/wireless-adapter-local (2026-11-08): `runtime::link::rfu`
emulates the adapter on each console's port and the radio between them,
in one process; its module doc says how the port and the radio work.
What the docs don't say:

- **One guess beyond the docs:** a searching adapter keeps listing a host
  it heard for 3 seconds, across searches (`HEARD_FOR`). Emerald's Union
  Room switches each console between hosting and searching every second
  or so; with only what's open at the instant of each poll, BOB's
  trading-board offer reached ALICE too rarely to check the board. afska's
  note that a vanished host drops off after 3 s is the basis; whether a
  real adapter keeps the list across `0x1C`-`0x1E` rounds is unmeasured.
- **Timing.** A word takes 256 cycles at 2 MHz, 2048 at 256 kHz; the
  adapter clocks a word 700 cycles after the GBA arms. librfu's own
  timeouts (80 to 130 ms a word) never come near.

Not done: Berry Crush and the other wireless games, a check with more
than two adapters, and the adapter's state in save states.

## The radio on the server

multiplayer/wireless-radio-netplay (2026-11-12): each player runs only
their own Emerald and adapter (`Wireless::networked`), and the radio is a
`gbaa-server` room's (option F). The server's `runtime::link::rfu::air::Air`
is the one place that says who hosts, who is whose child and where packets
go; each adapter answers its GBA at once from what it last heard.

- **Packets are queued, not overwritten.** The local radio's rhythm, a
  child's packet waiting for the host's next, lost packets over a
  network: the host numbers its children's packets (`link_rfu_2.c`,
  `childRecvIds`, three bits) and calls five out of turn in a row a link
  error (`0x8100`), and under calm's jitter a child often sent twice
  before the host's next packet came, the first overwritten. A host's
  packet now goes to every child and a child's to its host as each is
  sent, queued eight deep.
- **The 3 s memory is still needed.** Without it, at 100 and 120 ms each
  way BOB's offer never showed on ALICE's board, though 0–80 and 150–200
  ms passed: a host is open only part of the time, between searches of
  its own, and whether ALICE's board reads it while the server last said
  "open" depends on the delay. With it every latency to 200 ms trades. Its
  cost: the first `Connect` can go to the host's ID from before it last
  reopened and be refused, so the trade connects one retry later.

**How much latency it takes** (`emerald-wireless --sim-ms N`, simulated
time, no jitter or loss, 2026-11-12): librfu's own timeouts are not what
limits it. The link held at 200 ms each way (about 800 ms round trip
between the consoles) with no link error. What gives out first is the
Union Room's handshake after connecting: at 250 ms each way the
connection is made but given up within about 4 seconds, with no link
error. From 100 ms on, every exchange in the room takes longer (the trade
screen 30 seconds later). Real paths add jitter and loss, which the sim
leaves out; calm's passed in real time (`just emerald-radio`).

## Sources

- pokeemerald decomp: `src/link.c` (cable), `src/link_rfu_2.c`,
  `src/librfu_*.c`, `src/union_room*.c` (wireless), `include/link.h`.
- GBATEK, serial communication sections (problemkaputt.de/gbatek.htm).
- mGBA network link issue: github.com/mgba-emu/mgba/issues/2379.
- Dolphin's integrated GBA: dolphin-emu.org/blog/2021/07/21/integrated-gba/.
- RetroArch netplay and run-ahead: docs.libretro.com/guides/runahead/,
  emulation.gametechwiki.com/index.php/RetroArch.
- GGRS: github.com/gschup/ggrs; docs.rs/crate/ggrs.
- afska's gba-link-connection (cable and wireless adapter docs):
  github.com/afska/gba-link-connection.
- Pokémon Emerald Online (2026):
  generationamiga.com/2026/08/06/pokemon-emerald-online-turns-the-gba-classic-into-a-browser-mmo/.
- VBA-M's link port: forums.dolphin-emu.org (VBA-M and Dolphin link threads).
- Emerald Rogue's own text (decoded from the ROM on quack, 2026-10-23):
  "Multiplayer Adventures", "Rogue Assistant", "only supported when
  playing using mGBA on Windows PC".
