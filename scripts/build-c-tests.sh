#!/usr/bin/env bash
set -euo pipefail
# Build into a private directory for lift-check when a new test has
# not been installed in the shared data directory yet.
data=$1
out=$2
shift 2
tc="$data/toolchains/arm-gnu-toolchain-15.2.rel1-x86_64-arm-none-eabi/bin"
agbcc="$data/src/agbcc-jzw"
for f in "$tc/arm-none-eabi-gcc" "$agbcc/agbcc" "$agbcc/libgcc.a"; do
    [ -e "$f" ] || { echo "no $f: run scripts/fetch-decomps.sh" >&2; exit 1; }
done
as=("$tc/arm-none-eabi-as" -mcpu=arm7tdmi -mthumb-interwork)
gcc=("$tc/arm-none-eabi-gcc" -mcpu=arm7tdmi -mthumb -mthumb-interwork -O2 -g -gdwarf-2 -gstrict-dwarf -ffreestanding -nostdlib -fno-tree-loop-distribute-patterns -Wall -Werror -Ic/common)
gcclib=$("${gcc[@]}" -print-libgcc-file-name)
dirs=(c/*/)
names=("$@")
if [ ${#names[@]} -gt 0 ]; then dirs=(); for n in "${names[@]}"; do dirs+=("c/$n/"); done; fi
for dir in "${dirs[@]}"; do
    [ -d "$dir" ] || { echo "no $dir" >&2; exit 1; }
    name=$(basename "$dir")
    [ "$name" = common ] && continue
    for cc in agbcc gcc; do
        obj="$out/build/$name-$cc"
        rm -rf "$obj" && mkdir -p "$obj"
        "${as[@]}" -o "$obj/crt0.o" c/common/crt0.s
        objs=("$obj/crt0.o")
        # A program's own assembly (c/jump's setjmp.s), the same for both.
        for s in "$dir"*.s; do
            [ -e "$s" ] || continue
            "${as[@]}" -o "$obj/$name-$(basename "$s" .s).o" "$s"
            objs+=("$obj/$name-$(basename "$s" .s).o")
        done
        for src in c/common/*.c "$dir"*.c; do
            o="$obj/$(basename "$(dirname "$src")")-$(basename "$src" .c)"
            if [ $cc = agbcc ]; then
                # pret's way: the C preprocessor, agbcc's cc1 to Thumb assembly, then as.
                "$tc/arm-none-eabi-cpp" -nostdinc -undef -DAGBCC -Ic/common "$src" -o "$o.i"
                "$agbcc/agbcc" -mthumb-interwork -Wimplicit -Wparentheses -Werror -O2 -fhex-asm -g -o "$o.s" "$o.i"
                "${as[@]}" -o "$o.o" "$o.s"
            else
                "${gcc[@]}" -c -o "$o.o" "$src"
            fi
            objs+=("$o.o")
        done
        lib=$([ $cc = agbcc ] && echo "$agbcc/libgcc.a" || echo "$gcclib")
        elf="$out/c-$name-$cc.elf"
        "$tc/arm-none-eabi-ld" -T c/common/gba.ld -o "$elf" "${objs[@]}" "$lib"
        if [ -n "${DISC_CHECK:-}" ]; then
            "$DISC_CHECK" rom "$elf" "$out/c-$name-$cc.gba" > /dev/null
        else
            "$tc/arm-none-eabi-objcopy" -O binary --gap-fill 0xff "$elf" "$out/c-$name-$cc.gba"
        fi
        echo "$out/c-$name-$cc.gba"
    done
done
