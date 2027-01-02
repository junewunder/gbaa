# c-hw: what it draws and plays

`just c-tests hw` builds this into `$GBAA_DATA/c/c-hw-agbcc.gba` and
`c-hw-gcc.gba`. It is the merge gate's native check (`just native-check`,
the last step of `gbaa check`): the agbcc build's lift against its play
build, every frame's picture, RAM, I/O, display memories and sound. So it
drives at once what a game does: a background and a sprite from the pad,
V-blank and timer IRQs, V-blank DMA, the PSG's square channels and both
FIFOs. Both builds are in the lift check too.

## Picture

Mode 0, BG0 and OBJ on, 1D OBJ mapping. Colours are BGR555.

- **The first frames** are black: set-up leaves DISPCNT at 0.
- **Then** BG0, screen block 31, a map of three 4bpp tiles (diagonal
  stripes, a box with a light top-left edge, a plain tile with one dot), a
  quarter of them flipped, in two palettes by 8x8-tile block.
- **Sprite 0**, 16x16: a ring (yellow, magenta or cyan), a centre that
  steps through four greys every 16 V-blanks, and an eye on its right,
  flipped when it last moved left.

The D-pad moves the sprite a pixel a frame (two with B) in a 1024x1024
world it can't leave; A steps its palette. The camera follows, keeping the
sprite's top-left within x 64-160 and y 40-104 of the screen until the
world's edge stops it.

## Sound

- **FIFO A** (left) plays a sawtooth whose step changes with each buffer
  and **FIFO B** (right) a square whose period does, both at 16384 Hz by
  DMA from double buffers of 256 samples. Timer 1 counts timer 0's
  overflows; its IRQ aims both channels at the other half and refills the
  one just played. Its first period is 8 samples longer, so a swap never
  falls on a refill.
- **Two words by hand** go into each FIFO before its DMA starts. Nothing
  but the sound shows a wrong first word (the registers' record keeps the
  last store), so FIFO A's is the agbcc build's planted wrong store: only
  the comparison of samples catches it.
- **PSG channels 1 and 2** play a 128-frame score (`sScore`): held and
  falling notes, a sweep up until it overflows, sweeps down, lengths that
  run out, a DAC switched off, the PSG at each of its three volumes. Each
  V-blank DMA3 copies the row `sound_step` made to
  `0x04000060`-`0x04000083`.
