# DMA sound design

How the runtime plays the GBA's sound, and why it is shaped as it is: the
two direct-sound channels (FIFO A and B, fed by timer-clocked DMA), the
PSG's four channels, and the desktop's playback. How each part works is the
module doc of `runtime::sound`, `runtime::sound::psg` and
`desktop::audio`. Decisions 11 (timing) and 13 (runtime) apply; generated
code doesn't change for sound.

The target is agb 0.13's mixer, as an agb ROM uses it:

- `mixer.enable()` sets timer 0's reload to `65536 − 16777216/f`, so it
  overflows once a sample; timer 1 cascades on it with reload
  `65536 − buffer_size` and its IRQ on, so it overflows once a buffer.
- `SOUNDCNT_H = 0x9A0C`: A and B at 100%, A to the left speaker, B to the
  right, both clocked by timer 0, both FIFOs reset. `SOUNDCNT_X` bit 7
  (master enable). `SOUNDBIAS |= 0x4000` (resolution only; the bias stays
  0x200).
- The timer-1 IRQ handler (`MixerBuffer::swap`) writes DMA1/DMA2's control
  0, the next buffer's halves as their sources, `FIFO_A`/`FIFO_B` as their
  destinations, then control `0xB640`: fixed destination, repeat, words,
  start timing 3 (special), enable. It never writes `DMAxCNT_L`.

At 18157 Hz (924 cycles a sample, 304-sample buffers) and 10512 Hz (1596,
176) a buffer is exactly one frame (228 × 1232 = 280,896 cycles), which is
what `just audio-check` asserts.

## FIFO-timed DMA: GBATEK's rule, not mGBA's phase

After a pop leaves the FIFO with 16 bytes or fewer, the walk runs the
feeder: exactly 4 words. `DMAxCNT_L` and destination address control are
ignored (agb never writes the count, and `dma::count()` would read its 0 as
0x4000). Enabling the channel doesn't run it; the first pop after it does.

This is GBATEK's rule ("16 bytes or less"). mGBA differs in phase, not in
the bytes: it pops whole words into a 4-byte shift register and asks for
DMA, before the pop, when fewer than 4 words are queued. The popped stream
is the same; when the refills happen relative to the swaps is not, so
mGBA's margin for the race below differs from ours. Compared with `just
mgba-audio-diff`, the popped streams are byte-identical from an mGBA state
(600 frames of the 18157 Hz ROM and 1000 of the 10512 Hz ROM, each from
frame 100), so GBATEK's rule stays. From reset both mismatch only by a
shift: mGBA's music starts 3 buffers later and then agrees to the end,
because without memory wait states agb's boot ran faster in ours. So the
sound oracle compares from a state.

A store to `FIFO_A`/`FIFO_B` pushes its bytes at the moment of the store:
a word store pushes 4, a halfword 2, a byte 1. mGBA pushes a whole word on
a halfword store, combining it with the register's other half; GBATEK says
the FIFOs take 8, 16 or 32-bit writes. Nothing we target writes them
narrower than a word. Channel 3's special timing (video capture) and a
special-timing DMA1/2 not aimed at a FIFO still never run.

## Timing: can a FIFO run dry between ticks?

No, not from tick granularity. Generated code ticks only at block exits
(decision 11), and a block is at most 256 instructions. The largest
per-instruction estimate is `ldm` of 16 registers including pc, 20 cycles,
so a block is at most 5,120 cycles: 5.5 samples at 924 cycles, 3.2 at
1596. But a sync doesn't "catch up" a FIFO in bulk: it walks the overflows
since the last sync one by one, and each pop's refill runs right after that
pop, in the same step. The sequence of pops and pushes is the one the
hardware would produce whatever the tick spacing; only *when* the host
computes it is late, by at most one block.

That lateness has two visible effects, both bounded by one block:

1. **The DMA reads memory late.** A refill due at cycle T reads its 16
   bytes when the walk reaches it, after any stores the CPU made in the
   rest of that block. agb never writes the buffer that's playing (it
   mixes into a third buffer, `MixerBufferState::should_calculate`), so the
   bytes are the same.
2. **Stores land at the block's start.** Inside a block `Io::now` is the
   block's start time, so `run_timers` before a store walks only the
   overflows due before the block began. A re-latch store is seen *earlier*
   relative to the pops than on hardware, never later.

What can go wrong is the buffer swap. At 16 bytes a refill and one pop a
sample, the FIFO refills every 16 samples, and 304 and 176 are both
multiples of 16, so the refill phase is fixed relative to the swaps. From
the first enable (FIFO empty; the first pop pops nothing, refills to 16;
the second refills to 31; then every 16th pop refills to 32), refills fall
on the first pop after each swap: the swap's own pop leaves 17 bytes, the
next leaves 16 and refills. So **the IRQ handler must re-latch DMA1/2
within one sample period of the timer-1 overflow** (924 cycles at 18157
Hz, 1596 at 10512 Hz), or that refill reads 16 bytes past the end of the
old buffer. On hardware agb's handler makes it; in our runs the IRQ is
taken at the next instruction (interpreter) or the next block exit
(generated code), and the handler's store counts from its block's start.
The sound state measures the margin (`gbaa-desktop` prints `swap to
relatch max …` on stderr). Over 600 frames, interpreted and recompiled,
IWRAM code compiled or not, no sample was popped and no refill
fell between a swap and its re-latch; the worst was 247 cycles, a quarter
of the 18157 Hz period. This is measured, not proven: a block exit up to
5,120 cycles after the overflow could exceed the period, and
`audio-check`'s hash comparison is what would catch it. A mismatch traced
to this race is a stop condition to report, not something to fix around
in codegen.

The first buffer after `enable()` is 320 bytes long in the popped stream,
not 304: the DMA starts with an empty FIFO, refills on the first two pops
instead of one, and so reads 16 bytes past the first buffer's end before
the next swap. After that every buffer contributes exactly its 304 (or
176) bytes in order. Those 16 bytes come in the first few frames and the
same way in both of our runs.

## Edge cases

From GBATEK ("Sound Channel A and B – DMA Sound") and mGBA
(`src/gba/audio.c`, `GBAAudioWriteFIFO`, `GBAAudioSampleFIFO`):

- **Pop from an empty FIFO:** the output sample becomes 0. mGBA pops whole
  words into a 4-byte shift register and, once that's drained and the FIFO
  is empty, outputs 0; GBATEK doesn't say. The pop still counts as a sample
  and still triggers the refill check (0 ≤ 16).
- **Push to a full FIFO:** the byte is dropped. mGBA's ring overwrites its
  oldest word, which loses everything but the newest word; GBATEK doesn't
  say. With the refill threshold at 16 and 16 bytes a refill, DMA alone can
  never overfill; only a CPU store can.
- **FIFO reset** (`SOUNDCNT_H` bit 11 for A, 15 for B, write-only, not
  stored): empties the FIFO. The current output sample stays until the next
  pop (mGBA likewise keeps its shift register).
- **Reads** of `FIFO_A`/`FIFO_B` return 0 (write-only).
- **Master disable** (`SOUNDCNT_X` bit 7 clear): no pops, no records. The
  FIFOs keep their contents. It also zeroes the PSG registers
  (`0x060`–`0x081`) and `SOUNDCNT_H`'s low byte, as mGBA does, and stops
  channels 1 and 2.

## The sample stream

**The popped bytes are the primary output.** Each overflow of a timer that
pops at least one FIFO makes one record: FIFO A's output sample and FIFO
B's, as `i8`. A FIFO that this timer doesn't clock keeps its last output in
the record. The FIFO dump (`--fifo-dump F`) is the records in order, `A0 B0
A1 B1 …`, one byte each, no header; `--audio-hash` prints FNV-1a 64 over
exactly those bytes. The PSG dump (`--psg-dump F`) is the PSG's grid
samples, the oracle's stream for the PSG.

**Mapping to `i16` stereo** is a separate step, done per record with the
registers as they are at the pop (the hardware mixes continuously, so a
register write applies from the next sample):

```
contribution(s, full) = full ? 4·s : 2·s        (100% / 50%, SOUNDCNT_H bit 2 / 3)
left  = Σ contribution of A if bit 9, of B if bit 13
right = Σ contribution of A if bit 8, of B if bit 12
bias  = SOUNDBIAS & 0x3FE                         (bits 1–9; default 0x200)
out   = (clamp(bias + side, 0, 0x3FF) − 0x200) · 64
```

That is GBATEK's 10-bit DAC: direct sound adds `±4·s` (100%) to the bias
and the sum clips to 0–0x3FF; centring on 0x200 and scaling by 64 maps
100%-volume `i8` exactly onto the `i16` range (`s · 256`). The PSG's share
at the record's cycle is added to each side before the clip, as mGBA adds
it. `SOUNDBIAS`'s resolution bits (14–15) set the hardware's PWM rate and
don't change the values.

Note agb 0.13's routing: its mixer puts what it calls the right channel in
FIFO A, and `SOUNDCNT_H` sends A to the **left** speaker (bit 9; GBATEK and
mGBA agree on the bit). So a stereo WAV plays left/right swapped on
hardware. We reproduce the hardware; the ground truth below compares FIFO
bytes and is unaffected.

## agb 0.13's mixer arithmetic, and the ground truth

Re-derived from `agb-0.13.0/src/sound/mixer/{mixer.s, sw_mixer.rs, hw.rs}`
and `agb_sound_converter-0.13.0/src/lib.rs`:

1. **Storage.** `include_wav!` reads the WAV with hound. For 8-bit PCM,
   hound's `i32` samples are `wav_u8 − 128` (8-bit WAV is unsigned), and
   `reduction = bits − 8 = 0`, so each stored byte is `wav_u8 − 128` as
   `i8`, interleaved in file order: `data[2i] = L_i`, `data[2i+1] = R_i`.
2. **Mix** (`agb_rs__mixer_add_stereo`, one stereo channel, working buffer
   zeroed, volume `Num<i16,4>` 1.0 = 16). `ldrsh` loads `data[2i] |
   data[2i+1] << 8`, sign-extended. The next three instructions build
   `r6 = sext(data[2i]) << 16 | (sext(data[2i+1]) & 0xFFF)`; `mla` adds
   `r6 · 16`. With one channel there are no carries between the halves, so
   word `i` of the working buffer is: upper halfword `16 · L_i`, lower
   halfword `16 · R_i`. (agb's comments call the lower half "L"; the bytes
   say it holds `data[2i+1]`, the WAV's right channel.)
3. **Collapse** (`agb_rs__mixer_collapse`). For each word, the lower
   halfword `asr 4` (via `lsl 16; asr 20`) gives `R_i`, the upper `asr 20`
   gives `L_i` exactly (the lower half is below 2^20, so it never rounds
   into the upper). Each is `127 + s`, clamped by `clamp_s8` to 0–255
   (only `s = −128`, giving −1, clamps, to 0), then `eor 0x80` and stored as
   a byte: `(127 + s) − 128 = s − 1`, or −128 for `s = −128`. So a byte is
   `max(s − 1, −128)`. The lower-half bytes (`R`) go to the buffer's first
   half (`str r12, [r0], #4`), the upper-half bytes (`L`) to its second half
   (`str r3, [r0, r4]`, `r4 = buffer_size`).
4. **Routing** (`MixerBuffer::swap`, `hw.rs`). The first half is DMA1's
   source, feeding `FIFO_A`; the second half DMA2's, feeding `FIFO_B`.
5. **Playback position.** A stereo channel advances `2 · buffer_size` bytes
   a buffer (`playback_speed = 2`), so consecutive buffers carry
   consecutive WAV frames with no gaps or repeats.

So, with `s = wav_u8 − 128` and the `i8` FIFO byte:

```
FIFO A byte = max(wav_R − 129, −128)
FIFO B byte = max(wav_L − 129, −128)
```

## The PSG

Channels 1–4 are a port of mGBA 0.10.5's model, since the oracle is mGBA;
`runtime::sound::psg`'s module doc says what that model does.

**States.** `runtime::state` loads mGBA's PSG state as mGBA's loader does:
it replays the I/O registers through the write handlers, then lays the
saved channel state over them, then rewrites each channel's control
register (restart clear) as mGBA's `GBAAudioDeserialize` does. mGBA's I/O
registers don't keep the frequencies or channel 3's rate (write-only), so
after a load they run at 0 until the game writes them, in mGBA and in
ours; and channel 3, if playing, steps next `4 · 4102` cycles after the
load. The loader also runs a V-blank or H-blank DMA that mGBA had started
but not run (`nextCount` set: a frame ends just after the blank, before
its DMA), and gives the clock 2^32 cycles of headroom so times before the
save stay positive.

**Where ours can still differ.** A DMA runs whole at its start cycle in
ours; in mGBA each unit takes its memory's time, so the ninth word of a
V-blank DMA lands tens of cycles later. A register that DMA writes just
before a sample is taken can then miss that sample in mGBA and not in ours.

**Without a FIFO timer.** With the master on and no timer clocking a FIFO,
there are no records, so the stream's samples (`--wav` and playback) come
from the PSG's grid instead, while `--fifo-dump` and `--audio-hash` stay
FIFO records only. A chunk can hold both kinds (a game starting its FIFO
timer mid-frame), so playback resamples each run at its own rate. A WAV
has one rate, the last sample's, so a run that switches plays its other
part off-speed there.

**The checks** (`just psg-square`, `just psg-wave-noise`) write the PSG's
registers by DMA3 each V-blank, so writes land at the same cycle in both
emulators. Channel 3 is written only in the rows that change it, by a
one-shot V-blank DMA2 the CPU arms the frame before: each `SOUND3CNT_X`
store re-times it, and a V-blank late in a sample period (every eighth
frame) would put that in a different sample in mGBA. The CPU writes wave
RAM after a V-blank, to the bank not played only.

## Playback

`gbaa-desktop`'s window plays the stream through the host's default output
device with `cpal` (ALSA on Linux, so through PipeWire's ALSA plugin;
`alsa-lib-devel` is the only build dependency).

### Level: how loud, and the default gain

`mix()` maps the DAC's 10 bits to `i16` as `(sum - 0x200) * 64`, so a
full swing is full scale. mGBA's `_applyBias` maps the same sum as
`(sum - bias) * masterVolume * 3 >> 4`, which at its default 100%
(`masterVolume` 0x100) is `* 48`: three quarters of ours, **2.50 dB
quieter**. `mix()` stays as it is, since the oracle's audio hashes depend
on it; any gain goes in playback.

Measured 2026-10-28 with `just audio-loudness` over agb, Emerald, Kirby,
Minish Cap and Metroid scenes: the gap to mGBA is the formula's 2.50 dB
everywhere, and next to desktop audio (streaming services normalise to
about -14 LUFS, broadcast to -23, games mostly -16 to -23) ours is at the
loud end or past it: median about -15 LUFS, up to -6.5 with full-scale
peaks (Metroid's title), -19 at the quietest.

**Default gain: -6 dB (× 0.5)** (`audio::DEFAULT_GAIN`). It puts the median
near -21 LUFS, the loudest measured at -12.5 and the quietest at -25,
inside or at the edges of the desktop range, and leaves peaks 6 dB under
full scale. It is 3.5 dB quieter than mGBA at 100%; matching mGBA exactly
would be -2.5 dB (× 0.75), which still leaves Metroid at -9 LUFS, louder
than anything else on a desktop.

**Windows, louder still** (volume/windows-loud, read 2026-10-29, not
heard). The report came from a build before the default gain, so both
platforms played at full scale. Nothing in our path scales differently
on Windows: cpal 0.18.2's WASAPI backend opens a shared-mode stream in
the engine's mix format (`GetMixFormat`, F32 on every current Windows),
with `AUTOCONVERTPCM`, and never touches the session volume
(`ISimpleAudioVolume`), so a new app plays at 100% of the master. The
I16/I32/U16 paths use dasp's `s * 2^(n-1)`, saturating, right for our
±1.0; `interleave` puts L/R on the first two channels and silence on the
rest, the WAVEFORMATEXTENSIBLE order (FL, FR, FC, LFE, …), so 5.1/7.1
are not summed or doubled. The difference is the host: PipeWire/Pulse
restore a per-app stream volume and use a cubic volume curve, while a
Windows session starts at 100% and "Loudness Equalization" (a speaker
enhancement) lifts quiet content further. The −6 dB default is the fix
we can make; real-Windows confirmation is june's.

### Why the device paces the emulator

Two clocks (a display's 60 Hz and the device's sample clock) drift apart,
and one of them has to give: with the frame clock in charge the queue
drifts until it underruns or must drop samples. With the device in charge
the emulator follows the device's clock exactly and the frame rate gives
instead, by the device's clock error (typically well under 0.1%), which no
one can see. GBA's 59.73 fps against a 60 Hz monitor tears or stutters
either way. With sound off (`--mute`, or no device) a frame clock paces at
59.73 Hz. The queue's target and margin, and why a pull counts as played
before it is, are `desktop::audio`'s.

Drift between the stream's clock and the device's needs no correction of
its own: the pacer makes the emulator follow the device's clock. Rate
control (RetroArch's dynamic rate control, in effect) only smooths the
edges, steering around the queue's own running average rather than a
fixed level, because where the queue sits after a push depends on how the
device's pulls beat against the frames; so the pitch has no standing
offset.

### Checking what reached the speakers

`just audio-window` plays in a private headless KWin session (`cu
session`) whose sound goes to the `cu-silent` null sink. It checks the
session routes sound there before starting; a check during the run only
stops a stream sent elsewhere after up to 0.1 s of it played, so the first
check is what keeps sound off the speakers. To record what reached the
sink, record `cu-silent.monitor`: the sink is muted by default, so unmute
it while recording, then mute it again. Compared with the same run's
headless `--wav` resampled to 48 kHz, the recording matched (gain 1.000,
correlation 0.996 or better per channel from 2 s on, 2026-10-28).
