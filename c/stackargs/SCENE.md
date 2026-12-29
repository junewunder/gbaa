# Stack arguments

Two 32×32 squares should have the same colour. The red and blue channels
stay at 31 and 7. Green advances every 16 frames.

`draw_pair` writes three bytes on its stack. `paint` reads them through
argument five to draw the left square and writes the colour through
argument six. The caller reads that halfword to draw the right square.
Keeping either object solely in a Rust local breaks the corresponding
square. Both compilers first showed a difference at frame 2.

Run the standalone routes from the repository root with `route-check`
built in release mode.

```sh
set -e
export GBAA_DATA=${GBAA_DATA:-$HOME/.local/share/gbaa}
just c-tests stackargs
for cc in agbcc gcc; do
    name=c-stackargs-$cc
    rom="$GBAA_DATA/c/$name.gba"
    just lift "$rom" "out/lift-$name"
    just recompile "$rom" "out/$name" --timing native
    just build-recompiled "out/$name"
    just capped 3G target/release/route-check --native \
        "target/recompiled/release/gbaa-native-$name" \
        "target/recompiled/release/gbaa-$name" "c/stackargs/$cc-600.toml"
done
```
