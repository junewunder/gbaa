# Stack arguments

Two 32×32 squares should have the same colour. The red and blue channels
stay at 31 and 7. Green advances every 16 frames.

`draw_pair` writes three bytes on its stack. `paint` reads them through
argument five to draw the left square and writes the colour through
argument six. The caller reads that halfword to draw the right square.
Keeping either object solely in a Rust local breaks the corresponding
square. Both compilers first showed a difference at frame 2.

Both routes run for 600 frames and finish at hash `50f58b1c60b59325`.
The planted store changes the red channel in the caller's array.

```sh
just c-tests stackargs
just lift-check --only c-stackargs-agbcc --only c-stackargs-gcc
```
