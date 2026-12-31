#!/usr/bin/env bash
# Builds the experiment's own programs (agbcc) and the two by others (GCC),
# with their names files, into the new folder OUT: build.sh OUT SEED [SRC],
# from the repo's root. SRC holds the others' clones; without it they are
# left out.
set -euo pipefail
out=$1 seed=$2 src=${3:-}
[ -e "$out" ] && { echo "$out is there already" >&2; exit 1; }
data=${GBAA_DATA:-$HOME/.local/share/gbaa}
here=crates/ir-lab/unseen
tc=$data/toolchains/arm-gnu-toolchain-15.2.rel1-x86_64-arm-none-eabi/bin/arm-none-eabi-
agb=$data/src/agbcc-jzw
as=("${tc}as" -mcpu=arm7tdmi -mthumb-interwork)
gcc=("${tc}gcc" -mcpu=arm7tdmi -mthumb -mthumb-interwork -O2 -g -gdwarf-2 -gstrict-dwarf -ffreestanding -nostdlib -fno-tree-loop-distribute-patterns -w -Ic/common)
finish() { # NAME LIB OBJ..
    local n=$1 lib=$2; shift 2
    "${tc}ld" -T c/common/gba.ld -o "$out/$n.elf" "$@" "$lib"
    target/release/disc-check rom "$out/$n.elf" "$out/$n.gba" > /dev/null
    target/release/pret-names "$out/$n.elf" "$out/$n.gba" "$out/$n.toml" 0 > "$out/$n.log"
}
mkdir -p "$out"
"${as[@]}" -o "$out/crt0.o" c/common/crt0.s
own() {
    local n=$1 d=$out/$1.d s o
    mkdir -p "$d"
    python3 $here/layout.py $here/$n/layout.txt "$seed" > "$d/layout.h"
    for s in $here/$n/main.c c/common/draw.c c/common/lib.c; do
        o=$d/$(basename "$s" .c)
        "${tc}cpp" -nostdinc -undef -DAGBCC -Ic/common -I"$d" "$s" -o "$o.i"
        "$agb/agbcc" -mthumb-interwork -Wimplicit -O2 -fhex-asm -g -o "$o.s" "$o.i"
        "${as[@]}" -o "$o.o" "$o.s"
    done
    finish "$n" "$agb/libgcc.a" "$out/crt0.o" "$d"/{main,draw,lib}.o
}
other() { # NAME MODE DIR FILE..: what they leave undefined (art) becomes zeros
    local n=$1 mode=$2 dir=$3 d=$out/$1.d f; shift 3
    mkdir -p "$d"
    for f in "$@"; do "${gcc[@]}" "$mode" -Dmain=AgbMain -I"$dir" -c -o "$d/$(basename "$f" .c).o" "$dir/$f"; done
    "${gcc[@]}" -c -o "$d/lib_.o" c/common/lib.c
    "${tc}ld" -r -o "$d/all.obj" "$d"/*.o
    { echo '.section .rodata'; echo '.balign 4'
      "${tc}nm" -u "$d/all.obj" | awk '{print $2}' | { grep -v '^__' || true; } | while read -r s; do printf '.global %s\n.type %s,%%object\n.size %s,256\n%s: .space 256\n' "$s" "$s" "$s" "$s"; done; } > "$d/stub.s"
    "${as[@]}" -o "$d/stub.obj" "$d/stub.s"
    finish "$n" "$("${gcc[@]}" -print-libgcc-file-name)" "$out/crt0.o" "$d/all.obj" "$d/stub.obj"
}
pids=()
for n in harbour loom signal; do own $n & pids+=($!); done
if [ -n "$src" ]; then
    other x -mthumb "$src/HemantaBhattarai5i_Gba-Games/birendra-treasure-hunt" main.c & pids+=($!)
    other y -marm "$src/slumpolo76_gba-rally/src" main.c race.c raster.c audio.c & pids+=($!)
fi
for p in "${pids[@]}"; do wait "$p"; done
ls -l "$out"/*.gba
