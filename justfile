# The machine's build lock: every compile takes one of its slots (scripts/build-lock: 3, GBAA_BUILD_SLOTS), at 6 jobs, so lanes take turns three at a time. Recipes take it around the compile only, so running a built binary never waits; never run `just` under it (a recipe taking it under callers that hold every slot deadlocks).
lock := "env CARGO_BUILD_JOBS=6 " + justfile_directory() + "/scripts/build-lock"

# A memory cap for a heavy tool: `{{cap}} MemoryMax=8G <cmd>` runs it in a systemd scope of its own with that cap and no swap. gbaa-lift, gbaa-recompile, gbaa-holes, gbaa-lift-check and route-check (but its --args and --missing) refuse to run without one (crates/analysis/src/cap.rs; GBAA_UNCAPPED=1 skips that). Inside a job the factory starts (FACTORY_CAPPED_IN is set) it makes no scope, so the tool stays in the job's, under its cap and in its peak (a `systemd-run --scope` would leave it); off Linux there is no systemd. Either way `env MemoryMax=…` just runs the command.
cap := if env("FACTORY_CAPPED_IN", "") != "" { "env" } else if os() != "linux" { "env" } else { "systemd-run --user --scope -q -p MemorySwapMax=0 -p" }

# Lists the recipes.
default:
    @just --list

# Runs CMD under a memory cap of its own (MEM, such as 6G; no swap), as the heavy tools ask by hand: `just capped 6G target/release/gbaa-lift …`. Something that outlasts a shell call is a job instead: `gbaa job start --memory-max 6G --slot heavy -- CMD`.
capped mem +cmd:
    {{cap}} MemoryMax={{mem}} {{cmd}}

# Merge gate: format, lints, tests, the no_std builds of `runtime` and `armv4t`, and last `just native-check` (about a minute warm, several when runtime or codegen changed; in the gate since it broke unseen for a week).
check: check-nostd rebuildable
    cargo fmt --check
    {{lock}} cargo clippy --workspace --all-targets -- -D warnings
    {{lock}} cargo test -q --workspace --no-run
    cargo test --workspace
    just native-check

# Proves `runtime` and `armv4t` (decoder, semantics, interpreter) build without std (rust-toolchain.toml installs the target).
check-nostd:
    {{lock}} cargo build -p runtime -p armv4t --target riscv32imac-unknown-none-elf

# Downloads the CPU test suites into $GBAA_DATA (default ~/.local/share/gbaa). Idempotent.
fetch-tests:
    scripts/fetch-tests.sh

# SingleStepTests ARM7TDMI against the interpreter: the per-file pass table. Needs `just fetch-tests`.
sst:
    {{lock}} cargo test -q --release -p armv4t --test sst --no-run
    cargo test --release -p armv4t --test sst -- --nocapture

# SingleStepTests through the IR builder and evaluator, against the expected states and the interpreter: the same table, then blocks of opcodes run both ways. Needs `just fetch-tests`.
sst-ir:
    {{lock}} cargo test -q --release -p analysis --test sst_ir --no-run
    cargo test --release -p analysis --test sst_ir -- --nocapture --test-threads 1

# jsmolka's gba-tests in the interpreter on the runtime: pass, or the failing test's number (r12). Needs `just fetch-tests`.
gba-tests:
    #!/usr/bin/env bash
    set -u
    {{lock}} cargo build -q -p interp || exit 1
    status=0
    for t in arm thumb memory nes bios; do
        result=$(target/debug/gbaa-interp {{quote(gbaa_data / "gba-tests")}}/$t/$t.gba --test --frames 300 | tail -1) || status=1
        printf '%-8s %s\n' "$t" "$result"
    done
    exit $status

# armwrestler's pages through the interpreter and/or the recompiled build (RUNNER: interp, recompiled, both), read back by aw-check; fails on a BAD line, a short page or a changed known failure. Heavy when recompiled. Needs `just fetch-tests`.
armwrestler runner="both":
    #!/usr/bin/env bash
    set -u
    {{lock}} cargo build -q --release -p desktop -p aw-check || exit 1
    aw={{quote(gbaa_data / "armwrestler")}}
    case {{quote(runner)}} in
        both) runners="interp recompiled" ;;
        interp|recompiled) runners={{quote(runner)}} ;;
        *) echo "runner must be interp, recompiled or both" >&2; exit 2 ;;
    esac
    # Presses every 30 frames, each page dumped 20 frames after the press
    # that opens it. Start steps through the five ARM pages and back to the
    # menu; three downs reach THUMB ALU, and Start steps its three pages.
    script="start@30,start@60,start@90,start@120,start@150,start@180"
    script+=",down@210,down@225,down@240,start@270,start@300,start@330"
    pages="arm1:50 arm2:80 arm3:110 arm4:140 arm5:170 thumb1:290 thumb2:320 thumb3:350"
    # The original's seventh item, ARM V5TE, has no tests behind it: Test5
    # falls through to the Thumb launcher with test number -6, which jumps
    # through the Thumb table out of bounds. The fixed build removes it.
    v5te="down@30,down@45,down@60,down@75,down@90,down@105,start@135"
    # Every page's result count, from the source's DrawResult calls.
    results=79
    status=0
    # run RUNNER ROM FRAMES SCRIPT PNG LOG: one headless run, dumping its
    # last frame; a recompiled run's dispatcher counts (stderr) go to LOG.
    run() {
        local args=("$aw/$2" --headless --timing exact --frames "$3" --input "$4" --dump "$5")
        if [ "$1" = interp ]; then
            target/release/gbaa-desktop "${args[@]}"
        else
            just run-recompiled "out/$(basename "$2" .gba)" "${args[@]}" 2>"$6"
        fi
    }
    for runner in $runners; do
        v5te_ok=1
        for build in fixed:armwrestler-gba-fixed.gba original:armwrestler.gba; do
            name=${build%:*} rom=${build#*:}
            dir=out/armwrestler-pages/$runner/$name files=()
            mkdir -p "$dir"
            # A failed run mustn't leave the last run's pages to be read.
            rm -f "$dir"/*.png "$dir"/*.txt
            echo "$name build, $runner:"
            if [ "$runner" = recompiled ]; then
                if ! just recompile "$aw/$rom" "out/$(basename "$rom" .gba)" --timing exact > "$dir/report.txt" 2>&1; then
                    cat "$dir/report.txt"; status=1
                    [ "$name" = original ] && v5te_ok=0
                    continue
                fi
                grep -E '^(functions|discovered|indirect)' "$dir/report.txt" | sed 's/^/    /'
            fi
            for p in $pages; do
                run "$runner" "$rom" "${p#*:}" "$script" "$dir/${p%:*}.png" "$dir/recompiled.txt" || status=1
                files+=("$dir/${p%:*}.png")
            done
            if [ "$runner" = recompiled ]; then
                # The last page's run replays the whole walk. All fallback
                # would prove nothing about the generated code.
                sed 's/^/    /' "$dir/recompiled.txt"
                if grep -q '^recompiled: 0 dispatcher calls' "$dir/recompiled.txt"; then
                    echo "    no generated code ran"; status=1
                fi
            fi
            target/release/aw-check "$aw/data/font8x8.pat" "${files[@]}" --expect $results || status=1
        done
        [ $v5te_ok = 1 ] || continue
        dir=out/armwrestler-pages/$runner/original
        run "$runner" armwrestler.gba 200 "$v5te" "$dir/v5te.png" "$dir/v5te-recompiled.txt" || status=1
        # The menu showing still (a missed press) isn't the known failure:
        # the screen must be cleared and stay black.
        if target/release/aw-check --blank "$dir/v5te.png"; then
            echo "ARM V5TE                 blank      (known failure: no tests behind the item)"
        else
            echo "ARM V5TE                 drew something: the known failure changed"; status=1
        fi
    done
    exit $status

# Slow decoder checks: all 2^32 ARM words against the reference decoder, and every SingleStepTests opcode against its class.
decode-sweep:
    {{lock}} cargo test -q --release -p armv4t --no-run
    cargo test --release -p armv4t -- --ignored

# Assembly-text check: armv4t's `insn!` text against arm-none-eabi-objdump's, normalised, on jsmolka's arm.gba and thumb.gba (discovered code and every word) and every instruction of pokeemerald.elf; fails on any mismatch.
insn-text:
    #!/usr/bin/env bash
    set -eu
    od={{quote(gbaa_data / "toolchains/arm-gnu-toolchain-15.2.rel1-x86_64-arm-none-eabi/bin/arm-none-eabi-objdump")}}
    g={{quote(gbaa_data / "gba-tests")}}
    elf={{quote(gbaa_data / "src/pokeemerald/pokeemerald.elf")}}
    {{lock}} cargo build -q --release -p insn-text-check
    c=target/release/insn-text-check
    status=0
    for run in "rom $g/arm/arm.gba" "rom $g/thumb/thumb.gba" "image $g/arm/arm.gba arm" "image $g/thumb/thumb.gba thumb" "elf $elf"; do
        set -- $run
        echo "== $run"
        "$c" "$1" "$od" "${@:2}" || status=1
    done
    exit $status

# Discovery-accuracy check (decision 5): truth from the pokeemerald ELF, then precision/recall of a discovered-starts file.
gbaa_data := env("GBAA_DATA", home_directory() / ".local/share/gbaa")
roms := env("GBAA_ROMS", home_directory() / "ROMs/gba")
disc_truth := gbaa_data / "truth/pokeemerald.funcs.tsv"

# Writes the function-start truth file of any ELF (function symbols, mode from bit 0), by default to $GBAA_DATA/truth/<name>.funcs.tsv.
disc-truth elf=(gbaa_data / "src/pokeemerald/pokeemerald.elf") out="":
    #!/usr/bin/env bash
    set -eu
    elf={{quote(join(invocation_directory(), elf))}}
    out={{quote(if out == "" { "" } else { join(invocation_directory(), out) })}}
    [ -n "$out" ] || out={{quote(gbaa_data / "truth")}}/"$(basename "$elf" .elf)".funcs.tsv
    {{lock}} cargo build -q -p disc-check
    target/debug/disc-check truth "$elf" "$out"

# Scores a discovered-starts file against a truth file (by default Emerald's); exits non-zero on a misaligned ARM start.
disc-score file show="20" truth=disc_truth:
    {{lock}} cargo build -q -p disc-check
    target/debug/disc-check score {{quote(join(invocation_directory(), truth))}} {{quote(join(invocation_directory(), file))}} --show {{show}}

# Jump-table check (decision 5c): recovered tables and far jumps scored against both pokeemerald ELFs' truth (jt-check's doc). Needs pret's two builds in $GBAA_DATA.
jt-score:
    #!/usr/bin/env bash
    set -u
    {{lock}} cargo build -q --release -p jt-check || exit 1
    status=0
    # The modern build's five subsets were checked by hand: two tables have
    # a dead entry 0 (Cmd_drawlvlupbox, AddPointsOnFainting),
    # LoadBattlePyramidObjectEventTemplates' two switch on a field of a
    # const ROM table whose values pick 4 of 5 cases and 1 of 5, and
    # GetPokeblocksFlavor's (GetPokeblockData inlined into its unrolled
    # loop) is entered only with the best flavor so far at 0 to 2: fields
    # 1 to 3 of 0 to 6, the later ones loaded directly.
    # The far-jump bars (decision 5a): the research reached 547/548 and
    # 721/732; keeping a probe's answer when it reaches no return (#25)
    # and the agb rules (#30) reach these.
    for build in "pokeemerald 676 0 548" "pokeemerald_modern 612 5 726"; do
        set -- $build
        target/release/jt-check {{quote(gbaa_data / "src/pokeemerald")}}/$1.elf --expect $2 --max-subset $3 --expect-far $4 || status=1
    done
    exit $status

# Code discovery (decision 5) on a ROM: writes its discovered-starts file (by default $GBAA_DATA/disc/<name>.starts) and prints the counts.
discover rom out="":
    #!/usr/bin/env bash
    set -eu
    rom={{quote(join(invocation_directory(), rom))}}
    out={{quote(out)}}
    [ -n "$out" ] || out={{quote(gbaa_data / "disc")}}/"$(basename "$rom" .gba)".starts
    {{lock}} cargo build -q --release -p disc-check
    target/release/disc-check discover "$rom" "$out"

# Discovery on a pret build (pokeemerald or pokeemerald_modern) scored against its ELF; Emerald must beat the gbadisasm baseline. Needs `just fetch-pret`.
disc-pret build="pokeemerald":
    #!/usr/bin/env bash
    set -eu
    src={{quote(gbaa_data / "src/pokeemerald")}}
    truth={{quote(gbaa_data / "truth")}}/{{build}}.funcs.tsv
    starts={{quote(gbaa_data / "disc")}}/{{build}}.starts
    {{lock}} cargo build -q --release -p disc-check -p jt-check
    target/release/disc-check truth "$src/{{build}}.elf" "$truth"
    target/release/disc-check discover "$src/{{build}}.gba" "$starts"
    bar=""
    [ {{build}} = pokeemerald ] && bar="--min-precision 0.9987 --min-recall 0.9349"
    status=0
    target/release/disc-check score "$truth" "$starts" --show 10 $bar || status=1
    target/release/jt-check "$src/{{build}}.elf" --discover --show 5
    exit $status

# Clones pret's pokeemerald, pokefirered and agbcc, pinned by commit, into $GBAA_DATA/src and builds pokeemerald{,_modern}.elf and pokefirered.elf (scripts/fetch-pret.sh; never fetches a ROM, the build checks its SHA1). Idempotent.
fetch-pret:
    scripts/fetch-pret.sh

# Clones and builds Emerald Rogue's source, pinned (scripts/fetch-rogue.sh): the truth for xmatch's names on Rogue. Needs `just fetch-pret`. About 2 min.
fetch-rogue:
    scripts/fetch-rogue.sh

# Clones and builds the tmc, mzm and katam decomps byte-identical to the owner's ROMs, pinned (scripts/fetch-decomps.sh). Needs `just fetch-pret`. About 3 min the first time.
fetch-decomps:
    scripts/fetch-decomps.sh

# Source maps from the decomps' symbols (pret-names): $GBAA_DATA/names/{tmc,mzm,katam}.toml, for june's Minish Cap, Metroid: Zero Mission and Kirby & the Amazing Mirror. Needs `just fetch-decomps`.
decomp-names:
    {{lock}} cargo build -q --release -p pret-names
    target/release/pret-names {{quote(gbaa_data / "src/tmc/tmc.elf")}} {{quote(gbaa_data / "src/tmc/tmc.gba")}} {{quote(gbaa_data / "names/tmc.toml")}} 0
    target/release/pret-names {{quote(gbaa_data / "src/mzm/mzm_us.elf")}} {{quote(gbaa_data / "src/mzm/mzm_us.gba")}} {{quote(gbaa_data / "names/mzm.toml")}} 0
    target/release/pret-names {{quote(gbaa_data / "src/katam/katam.elf")}} {{quote(gbaa_data / "src/katam/katam.gba")}} {{quote(gbaa_data / "names/katam.toml")}} 0

# A C program's names files (c/README.md; native/lift-value-args): pret-names on `just c-tests`' two builds of c/NAME, its source read from c/NAME (the #define families its calls pass), into names/c-NAME-{agbcc,gcc}.toml. Seconds.
c-names name:
    {{lock}} cargo build -q --release -p pret-names
    for cc in agbcc gcc; do target/release/pret-names {{quote(gbaa_data / "c")}}/c-{{name}}-$cc.elf {{quote(gbaa_data / "c")}}/c-{{name}}-$cc.gba names/c-{{name}}-$cc.toml 0 --src c/{{name}}; done

# Rogue's source map from that build's symbols (pret-names): writes $GBAA_DATA/names/pokeemerald-rogue.toml. Needs `just fetch-rogue`.
rogue-names show="10":
    {{lock}} cargo build -q --release -p pret-names
    target/release/pret-names {{quote(gbaa_data / "src/pokeemerald-rogue/pokeemerald.elf")}} {{quote(gbaa_data / "src/pokeemerald-rogue/pokeemerald.gba")}} {{quote(gbaa_data / "names/pokeemerald-rogue.toml")}} {{show}}

# A pret build's source map (pret-names): $GBAA_DATA/names/<build>.toml, and the report. BUILD: pokeemerald, pokeemerald_modern or pokefirered. Needs `just fetch-pret`.
pret-names build="pokeemerald" show="10":
    {{lock}} cargo build -q --release -p pret-names
    target/release/pret-names {{quote(gbaa_data / "src" / replace(build, "_modern", ""))}}/{{build}}.elf {{quote(gbaa_data / "src" / replace(build, "_modern", ""))}}/{{build}}.gba {{quote(gbaa_data / "names")}}/{{build}}.toml {{show}}

# Emerald's songs to MIDI (gbaa-assets songs): out/assets/emerald/songs/*.mid and manifest.toml. Needs `just fetch-pret` and `just pret-names`.
assets-songs rom=(gbaa_data / "src/pokeemerald/pokeemerald.gba") out="out/assets/emerald":
    {{lock}} cargo build -q --release -p interp -p assets
    mkdir -p {{out}}
    target/release/gbaa-interp {{quote(rom)}} --frames 300 --m4a-log {{out}}/m4a.log > /dev/null
    target/release/gbaa-assets songs {{quote(rom)}} {{out}}/m4a.log {{out}} --names {{quote(gbaa_data / "names/pokeemerald.toml")}}

# The songs against pret's mid2agb and built .s (gbaa-assets check-pret songs); fails below 530 of 530. Run `just assets-songs` first.
assets-check-songs out="out/assets/emerald":
    {{lock}} cargo build -q --release -p assets
    target/release/gbaa-assets check-pret songs {{quote(gbaa_data / "src/pokeemerald/pokeemerald.gba")}} {{out}} {{quote(gbaa_data / "src/pokeemerald")}} --min-exact 530 --min-events 530

# Emerald's graphics export (gbaa-assets graphics) from the routes recorded under out/assets/emerald (`just assets-record NAME` first): tiles, palettes, tilemaps, sprites, the manifest and pokeemerald-assets.toml.
assets-graphics rom=(gbaa_data / "src/pokeemerald/pokeemerald.gba") out="out/assets/emerald":
    {{lock}} cargo build -q --release -p assets
    rm -rf {{out}}/tiles {{out}}/palettes {{out}}/tilemaps {{out}}/sprites
    target/release/gbaa-assets graphics {{quote(rom)}} {{out}} --names {{quote(gbaa_data / "names/pokeemerald.toml")}} --names-out {{quote(gbaa_data / "names/pokeemerald-assets.toml")}}

# The graphics against pret's INCGFX files through gbagfx (gbaa-assets check-pret graphics); fails below 81 at bytes or rebuilds. Run `just assets-graphics` first.
assets-check-graphics out="out/assets/emerald":
    {{lock}} cargo build -q --release -p assets
    target/release/gbaa-assets check-pret graphics {{quote(gbaa_data / "src/pokeemerald/pokeemerald.gba")}} {{out}} {{quote(gbaa_data / "src/pokeemerald")}} --names {{quote(gbaa_data / "names/pokeemerald.toml")}} --min-bytes 81 --min-rebuilds 81

# The sprite sheets against pret's PNGs (gbaa-assets check-pret sprites); fails below 3 strips. Run `just assets-graphics` first.
assets-check-sprites out="out/assets/emerald":
    {{lock}} cargo build -q --release -p assets
    target/release/gbaa-assets check-pret sprites {{quote(gbaa_data / "src/pokeemerald/pokeemerald.gba")}} {{out}} {{quote(gbaa_data / "src/pokeemerald")}} --names {{quote(gbaa_data / "names/pokeemerald.toml")}} --min-strips 3

# Emerald's samples, voicegroups and soundfonts (gbaa-assets samples). Run `just assets-songs` first.
assets-samples out="out/assets/emerald":
    {{lock}} cargo build -q --release -p assets
    target/release/gbaa-assets samples {{quote(gbaa_data / "src/pokeemerald/pokeemerald.gba")}} {{out}} --names {{quote(gbaa_data / "names/pokeemerald.toml")}}

# The samples against pret's wav2agb and the ROM (gbaa-assets check-pret samples); fails below 544 of 544. Run `just assets-samples` first.
assets-check-samples out="out/assets/emerald":
    {{lock}} cargo build -q --release -p assets
    target/release/gbaa-assets check-pret samples {{quote(gbaa_data / "src/pokeemerald/pokeemerald.gba")}} {{out}} {{quote(gbaa_data / "src/pokeemerald")}} --min-exact 544

# Discovery on every ROM in $GBAA_ROMS (default ~/ROMs/gba) (or DIR): the per-ROM counts, starts files in $GBAA_DATA/disc/.
disc-all dir=roms:
    #!/usr/bin/env bash
    set -u
    {{lock}} cargo build -q --release -p disc-check || exit 1
    status=0
    for rom in {{quote(dir)}}/*.gba; do
        echo "$(basename "$rom")"
        target/release/disc-check discover "$rom" {{quote(gbaa_data / "disc")}}/"$(basename "$rom" .gba)".starts || status=1
    done
    exit $status

# BIOS calls each ROM makes (every swi in discovered code, IWRAM copies included) and which the runtime doesn't implement; crates/disc-check/src/swis.rs.
swis dir=roms:
    {{lock}} cargo build -q --release -p disc-check
    target/release/disc-check swis {{quote(dir)}}/*.gba

# Builds the first-frame agb ROM (gba-cart1) from its copy in $GBAA_DATA/src (never june's checkouts) into $GBAA_DATA/agb/<name>.{elf,gba}.
agb-build:
    #!/usr/bin/env bash
    set -eu
    out={{quote(gbaa_data / "agb")}}
    mkdir -p "$out"
    {{lock}} cargo build -q --release -p disc-check
    disc="$PWD/target/release/disc-check"
    for p in "gba-cart1 agb_template"; do
        set -- $p
        (cd {{quote(gbaa_data / "src")}}/$1 && env -u CARGO_TARGET_DIR -u RUSTUP_TOOLCHAIN {{lock}} cargo build -q --release)
        cp {{quote(gbaa_data / "src")}}/$1/target/thumbv4t-none-eabi/release/$2 "$out/$1.elf"
        "$disc" rom "$out/$1.elf" "$out/$1.gba"
    done

# Builds this repo's agb/ test programs (source only) from copies synced to $GBAA_DATA/src/<name>, into $GBAA_DATA/agb/<name>.{elf,gba}.
agb-tests:
    #!/usr/bin/env bash
    set -eu
    out={{quote(gbaa_data / "agb")}}
    mkdir -p "$out"
    {{lock}} cargo build -q --release -p disc-check
    disc="$PWD/target/release/disc-check"
    for dir in agb/*/; do
        name=$(basename "$dir")
        src={{quote(gbaa_data / "src")}}/$name
        mkdir -p "$src"
        rsync -a --delete --exclude target "$dir" "$src/"
        (cd "$src" && env -u CARGO_TARGET_DIR -u RUSTUP_TOOLCHAIN {{lock}} cargo build -q --release)
        cp "$src/target/thumbv4t-none-eabi/release/$name" "$out/$name.elf"
        "$disc" rom "$out/$name.elf" "$out/$name.gba"
        echo "$out/$name.gba"
    done

# Builds c/'s test programs with agbcc and with modern GCC into $GBAA_DATA/c/c-<name>-{agbcc,gcc}.{elf,gba} (c/README.md). NAMES: only those. Needs scripts/fetch-decomps.sh.
c-tests *names:
    #!/usr/bin/env bash
    set -euo pipefail
    data={{quote(gbaa_data)}}
    out="$data/c"
    tc="$data/toolchains/arm-gnu-toolchain-15.2.rel1-x86_64-arm-none-eabi/bin"
    agbcc="$data/src/agbcc-jzw"
    for f in "$tc/arm-none-eabi-gcc" "$agbcc/agbcc" "$agbcc/libgcc.a"; do
        [ -e "$f" ] || { echo "no $f: run scripts/fetch-decomps.sh" >&2; exit 1; }
    done
    {{lock}} cargo build -q --release -p disc-check
    disc="$PWD/target/release/disc-check"
    as=("$tc/arm-none-eabi-as" -mcpu=arm7tdmi -mthumb-interwork)
    gcc=("$tc/arm-none-eabi-gcc" -mcpu=arm7tdmi -mthumb -mthumb-interwork -O2 -g -gdwarf-2 -gstrict-dwarf -ffreestanding -nostdlib -fno-tree-loop-distribute-patterns -Wall -Werror -Ic/common)
    gcclib=$("${gcc[@]}" -print-libgcc-file-name)
    dirs=(c/*/)
    names=({{names}})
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
            "$disc" rom "$elf" "$out/c-$name-$cc.gba" > /dev/null
            echo "$out/c-$name-$cc.gba"
        done
    done

# Discovery on the agb ROM and the LLVM sample, scored against their ELFs; fails below each one's bar or on a false far jump. Needs `just agb-build`.
disc-agb:
    #!/usr/bin/env bash
    set -u -o pipefail
    {{lock}} cargo build -q --release -p disc-check -p jt-check || exit 1
    agb={{quote(gbaa_data / "agb")}}
    llvm={{quote(gbaa_data / "tools/jumptables/llvm-sample")}}
    status=0
    # name, ELF, ROM, precision and recall bars. The LLVM sample's misses
    # are linker veneers its switch reaches by `b`.
    for r in "gba-cart1 $agb/gba-cart1 1.0 0.98" "llvm-sample $llvm/llvm 1.0 0.57"; do
        set -- $r
        [ -f "$2.elf" ] && [ -f "$2.gba" ] || { echo "$1: no $2.elf/.gba (just agb-build)"; status=1; continue; }
        truth={{quote(gbaa_data / "truth")}}/$1.funcs.tsv
        starts={{quote(gbaa_data / "disc")}}/$1.starts
        echo "== $1"
        rm -f "$starts"
        target/release/disc-check truth "$2.elf" "$truth" > /dev/null || { status=1; continue; }
        target/release/disc-check discover "$2.gba" "$starts" | grep -E "^functions|never return|BIOS copy" || { status=1; continue; }
        target/release/disc-check score "$truth" "$starts" --show 5 --min-precision $3 --min-recall $4 || status=1
        jt=$(target/release/jt-check "$2.elf" --discover --show 5) || status=1
        grep -E "far-jump|far jump|code:" <<< "$jt"
        # No false far jump: the rule must not swallow a real call.
        grep -q "far-jump bls reached: .*, false 0," <<< "$jt" || { echo "FAIL: false far jumps"; status=1; }
    done
    exit $status

# Recompiles ROM into a crate at OUT (default out/<name>; gbaa-recompile's doc and usage list FLAGS). `--readable`/`--mod` prints are named from $GBAA_DATA/names.
[positional-arguments]
recompile rom out="" *flags:
    #!/usr/bin/env bash
    set -eu
    rom={{quote(join(invocation_directory(), rom))}}
    # No OUT (or a switch in its place): gbaa-recompile picks out/<name>.
    # FLAGS are passed as given, so a quoted `--name "Two Words"` stays one.
    out=("$2")
    [ -n "$2" ] || out=()
    shift 2
    {{lock}} cargo build -q --release -p codegen --bin gbaa-recompile
    {{cap}} MemoryMax=8G target/release/gbaa-recompile "$rom" "${out[@]}" "$@" --names-dir {{quote(gbaa_data / "names")}}

# Per-function differential runs (codegen::fn_diff): up to FUNCS functions in every configuration against the reference; ARGS: --exact. Heavy.
fn-diff rom funcs="200" *args:
    #!/usr/bin/env bash
    set -eu
    rom={{quote(join(invocation_directory(), rom))}}
    name=$(basename "$rom" .gba | tr 'A-Z' 'a-z' | sed -E 's/[^a-z0-9]+/-/g; s/^-+|-+$//g')
    out=out/fn-diff-"$name"
    {{lock}} cargo build -q --release -p codegen --bin gbaa-recompile
    {{cap}} MemoryMax=8G target/release/gbaa-recompile --fn-diff "$rom" "$out" --names-dir {{quote(gbaa_data / "names")}} {{funcs}}
    just build-recompiled "$out"
    systemd-run --user --scope -q -p MemoryMax=3G -p MemorySwapMax=0 \
        target/recompiled/release/gbaa-fn-diff-"$name" "$rom" {{args}}

# Flag liveness on against off: both builds' exact states compared along ROUTEs (route-check --same-states; ARGS: [--every N] ROUTE…). Heavy: two generated crates.
liveness-states rom +args:
    #!/usr/bin/env bash
    set -eu
    rom={{quote(join(invocation_directory(), rom))}}
    name=$(basename "$rom" .gba | tr 'A-Z' 'a-z' | sed -E 's/[^a-z0-9]+/-/g; s/^-+|-+$//g')
    {{lock}} cargo build -q --release -p codegen --bin gbaa-recompile
    {{lock}} cargo build -q --release -p route-check
    {{cap}} MemoryMax=8G target/release/gbaa-recompile "$rom" out/"$name"-liveness --timing exact > /dev/null
    {{cap}} MemoryMax=8G target/release/gbaa-recompile "$rom" out/"$name"-no-liveness --timing exact --no-flag-liveness > /dev/null
    just build-recompiled out/"$name"-liveness
    just build-recompiled out/"$name"-no-liveness
    bin=target/recompiled/release/gbaa-"$name"
    GBAA_DATA={{quote(gbaa_data)}} {{cap}} MemoryMax=8G target/release/route-check --same-states "$bin"-liveness "$bin"-no-liveness {{args}}

# xmatch: match, name and score functions across ROMs (xmatch's doc: score, sweep, name, matrix, judge, library-names). `judge` spends model usage. Capped at 6 GB.
[positional-arguments]
xmatch +args:
    {{lock}} cargo build -q --release -p xmatch
    systemd-run --user --scope -q -p MemoryMax=6G -p MemorySwapMax=0 target/release/xmatch "$@"

# Library names for every ROM in ROMS no full map names, from the five references (xmatch library-names). Needs the pret and decomp builds and their names. Capped at 6 GB.
library-names roms=roms:
    {{lock}} cargo build -q --release -p xmatch
    systemd-run --user --scope -q -p MemoryMax=6G -p MemorySwapMax=0 target/release/xmatch library-names {{quote(roms)}} {{quote(gbaa_data / "names")}} \
        {{quote(gbaa_data / "src/pokeemerald/pokeemerald.gba")}} {{quote(gbaa_data / "names/pokeemerald.toml")}} \
        {{quote(gbaa_data / "src/pokefirered/pokefirered.gba")}} {{quote(gbaa_data / "names/pokefirered.toml")}} \
        {{quote(gbaa_data / "src/tmc/tmc.gba")}} {{quote(gbaa_data / "names/tmc.toml")}} \
        {{quote(gbaa_data / "src/mzm/mzm_us.gba")}} {{quote(gbaa_data / "names/mzm.toml")}} \
        {{quote(gbaa_data / "src/katam/katam.gba")}} {{quote(gbaa_data / "names/katam.toml")}}

# Cuts FUNCS into a mod copy at DIR (gbaa-recompile --cut; codegen::modcopy). NAMES "": the maps in $GBAA_DATA/names. Light.
mod-cut rom names dir +funcs:
    {{lock}} cargo build -q --release -p codegen --bin gbaa-recompile
    {{cap}} MemoryMax=8G target/release/gbaa-recompile {{quote(rom)}} {{ if names == "" { "--names-dir " + quote(gbaa_data / "names") } else { "--names " + quote(names) } }} --cut {{quote(dir)}} {{funcs}}

# Lists the functions that write and read FIELD (gbaa-recompile --find; codegen::find). NAMES "": the maps in $GBAA_DATA/names. Light.
mod-find rom names field:
    {{lock}} cargo build -q --release -p codegen --bin gbaa-recompile
    {{cap}} MemoryMax=8G target/release/gbaa-recompile --find {{quote(rom)}} {{quote(field)}} {{ if names == "" { "--names-dir " + quote(gbaa_data / "names") } else { "--names " + quote(names) } }}

# The recompiled build against --interp-blocks, exact states along ROUTEs (route-check --same-states; ARGS: [--every N] ROUTE…). Heavy.
block-timed-states rom +args:
    #!/usr/bin/env bash
    set -eu
    rom={{quote(join(invocation_directory(), rom))}}
    name=$(basename "$rom" .gba | tr 'A-Z' 'a-z' | sed -E 's/[^a-z0-9]+/-/g; s/^-+|-+$//g')
    {{lock}} cargo build -q --release -p route-check
    just recompile "$rom" out/"$name" --timing exact > /dev/null
    just build-recompiled out/"$name"
    bin=target/recompiled/release/gbaa-"$name"
    GBAA_DATA={{quote(gbaa_data)}} {{cap}} MemoryMax=8G target/release/route-check --same-states "$bin" "$bin --interp-blocks" {{args}}

# Asset overrides: exported files round-tripped, then the new-game route plain, with the unedited and the edited mod, per RUNNER (gbaa-assets check-overrides). Heavy when recompiled. Run `just assets-graphics` first.
assets-check-overrides runner="both" out="out/assets/emerald" recompiled="out/pokemon-emerald-version":
    #!/usr/bin/env bash
    set -eu
    case {{quote(runner)}} in
        both) runners="interp recompiled" ;;
        interp|recompiled) runners={{quote(runner)}} ;;
        *) echo "runner must be interp, recompiled or both" >&2; exit 2 ;;
    esac
    out={{quote(out)}}
    {{lock}} cargo build -q --release -p route-check -p assets -p desktop
    mapfile -t args < <(GBAA_DATA={{quote(gbaa_data)}} target/release/route-check --args units/emerald-newgame.toml)
    rom="${args[0]}"
    target/release/gbaa-assets check-overrides round-trip "$rom" "$out"
    target/release/gbaa-assets check-overrides edit "$out" --sprite 0x084975f8 --sheet 0x0836b9e0
    runs="$out/overrides/runs"
    for runner in $runners; do
        bin=(target/release/gbaa-desktop)
        if [ "$runner" = recompiled ]; then
            just recompile "$rom" {{quote(recompiled)}} --timing exact > /dev/null
            just build-recompiled {{quote(recompiled)}}
            name=$(sed -n 's/^name = "\(.*\)"/\1/p' {{quote(recompiled / "Cargo.toml")}} | head -1)
            bin=(systemd-run --user --scope -q -p MemoryMax=3G -p MemorySwapMax=0 target/recompiled/release/"$name")
        fi
        for mode in plain unedited edited; do
            rm -rf "$runs/$runner-$mode"
            mkdir -p "$runs/$runner-$mode"
            m=()
            [ "$mode" = plain ] || m=(--assets-mod "$out/overrides/$mode" --assets-manifest "$out/manifest.toml")
            "${bin[@]}" "${args[@]}" --headless --frame-hashes "$runs/$runner-$mode.hashes" --dump-dir "$runs/$runner-$mode" "${m[@]}"
        done
        echo "$runner:"
        target/release/gbaa-assets check-overrides frames "$runs/$runner-"{plain,unedited,edited}.hashes --differ 3800,5400
    done

# Where palette, VRAM and OAM bytes came from along route NAME, in the provenance build (runtime::prov): out/provenance/NAME/.
provenance name:
    #!/usr/bin/env bash
    set -eu
    {{lock}} cargo build -q --release -p route-check
    {{lock}} cargo build -q --release -p desktop --features provenance --target-dir target/prov
    out=out/provenance/{{name}}
    rm -rf "$out"
    mkdir -p "$out"
    mapfile -t args < <(GBAA_DATA={{quote(gbaa_data)}} target/release/route-check --args units/{{name}}.toml)
    target/prov/release/gbaa-desktop "${args[@]}" --headless --dump-dir "$out" --frame-times "$out/times.txt"
    ls "$out"/*.prov.txt

# The load and use logs along route NAME in the provenance build, checked by `gbaa-assets check-load-log`: out/assets/GAME/NAME/. Fails if a blob, range or tile is missed.
assets-record name game="emerald" names=(gbaa_data / "names/pokeemerald.toml"):
    #!/usr/bin/env bash
    set -eu
    {{lock}} cargo build -q --release -p route-check -p assets
    {{lock}} cargo build -q --release -p desktop --features provenance --target-dir target/prov
    mapfile -t args < <(GBAA_DATA={{quote(gbaa_data)}} target/release/route-check --args units/{{name}}.toml)
    rom="${args[0]}"
    out="out/assets/{{game}}/{{name}}"
    rm -rf "$out"
    mkdir -p "$out"
    target/prov/release/gbaa-desktop "${args[@]}" --headless --dump-dir "$out" --assets-log "$out"
    target/release/gbaa-assets check-load-log "$rom" "$out" --names {{quote(names)}}

# Play ROM in the window and extract what you see (gbaa-desktop --extract OUT, provenance build). RUNNER recompiled builds the ROM's crate (needs 7 GB available). ARGS go to gbaa-desktop.
play-extract rom=(roms / "Pokemon - Emerald Version.gba") out="out/assets/emerald" runner="interp" *args:
    #!/usr/bin/env bash
    set -eu
    rom={{quote(join(invocation_directory(), rom))}}
    out={{quote(out)}}
    mkdir -p "$out"
    case {{quote(runner)}} in
        interp)
            {{lock}} cargo build -q --release -p desktop --features provenance --target-dir target/prov
            target/prov/release/gbaa-desktop "$rom" --extract "$out" {{args}}
            ;;
        recompiled)
            name=$(basename "$rom" .gba | tr 'A-Z' 'a-z' | sed -E 's/[^a-z0-9]+/-/g; s/^-+|-+$//g')
            crate=out/"$name"
            [ -f "$crate/Cargo.toml" ] || just recompile "$rom" "$crate" > /dev/null
            avail=$(free -g | awk '/^Mem:/ {print $7}')
            if [ "$avail" -lt 7 ]; then
                echo "only ${avail} GB available, need 7 GB to build $crate; try again later" >&2
                exit 1
            fi
            {{lock}} systemd-run --user --scope -q -p MemoryMax=$(( avail - 3 ))G -p MemorySwapMax=0 cargo build -q --release --manifest-path "$crate/Cargo.toml" --target-dir target/recompiled-prov --features desktop/provenance
            bin=$(sed -n 's/^name = "\(.*\)"/\1/p' "$crate/Cargo.toml" | head -1)
            systemd-run --user --scope -q -p MemoryMax=3G -p MemorySwapMax=0 target/recompiled-prov/release/"$bin" "$rom" --extract "$out" {{args}}
            ;;
        *) echo "runner must be interp or recompiled" >&2; exit 2 ;;
    esac

# The extract-while-playing check (gbaa-assets check-extract) on a copy of out/assets/emerald. Needs `just assets-record emerald-newgame` and `just assets-graphics`.
play-extract-check:
    #!/usr/bin/env bash
    set -eu
    {{lock}} cargo build -q --release -p route-check -p assets
    {{lock}} cargo build -q --release -p desktop --features provenance --target-dir target/prov
    mapfile -t args < <(GBAA_DATA={{quote(gbaa_data)}} target/release/route-check --args units/emerald-newgame.toml)
    [ -f out/assets/emerald/manifest.toml ] || { echo "no out/assets/emerald/manifest.toml: run just assets-record emerald-newgame and just assets-graphics" >&2; exit 1; }
    out=out/assets/play-check
    rm -rf "$out"
    cp -r out/assets/emerald "$out"
    target/prov/release/gbaa-desktop "${args[0]}" --headless --timing exact --frames 6800 --input "${args[4]},start@6400,a@6460" --extract "$out"
    session=$(ls -d "$out"/play-* | tail -1)
    target/release/gbaa-assets check-extract "$out" "$session" --before out/assets/emerald/manifest.toml --min-new 5

# Kirby & the Amazing Mirror's controller and sprites into OUT (docs/research/kirby-controller.md); fails unless every move's state shows in the trace. About 25 s once built.
kirby-assets rom=(roms / "Kirby & The Amazing Mirror.gba") out="out/assets/kirby":
    #!/usr/bin/env bash
    set -eu
    rom={{quote(rom)}}
    out={{quote(out)}}
    {{lock}} cargo build -q --release -p assets -p codegen --bin gbaa-assets --bin gbaa-recompile
    {{lock}} cargo build -q --release -p desktop --features provenance --target-dir target/prov
    rm -rf "$out"
    mkdir -p "$out/moves"
    target/prov/release/gbaa-desktop "$rom" --headless --timing exact --frames 2620 \
        --input 'start@400,start@700,a@800,a@950,a@1100,a@1300,a@1500' --script scripts/kirby/moves.lua \
        --dump-at 1700,1800,1900,2000,2120,2180,2270,2330,2420,2520 --dump-dir "$out/moves" \
        --assets-log "$out/moves" > "$out/moves/trace.txt"
    # Stand, walk, run, jump rise, apex, fall, float inflate, flap, exhale, crouch, slide, inhale.
    for st in 0803ff65 080412ad 08041c51 080435f9 0804464d 08044fd5 08047815 080488e1 08049a61 08040931 08042e29 08054951; do
        grep -q " st=$st " "$out/moves/trace.txt" || { echo "no state $st in $out/moves/trace.txt" >&2; exit 1; }
    done
    target/release/gbaa-assets graphics "$rom" "$out"
    # Whole frames from the game's own sprite tables: every animation plain Kirby's AnimInfo table uses, in the pink palette.
    target/release/gbaa-assets sprite-tables "$rom" "$out" --tables 0x083B909C --anim-info 0x0834C5D4:185 \
        --palette 0x084BB12C --labels scripts/kirby/anims.toml
    {{cap}} MemoryMax=8G target/release/gbaa-recompile "$rom" --names names/kirby-amazing-mirror.toml --cut "$out/controller" \
        KirbyTask KirbyReadInput KirbyGroundAccel KirbyGroundFriction KirbyWalk KirbyJumpRise KirbyFall KirbyFloatFlap KirbySlide SpawnSlideAttack SpawnAirPuff

# The timing lab on Kirby (docs/research/why-timing-is-runtime.md): the real timing against four wrong ones; OUT/report.txt. About 90 s once built.
timing-lab rom=(roms / "Kirby & The Amazing Mirror.gba") out="out/timing-lab/kirby" train="3000" frames="4500":
    #!/usr/bin/env bash
    set -eu
    rom={{quote(rom)}}
    out={{quote(out)}}
    {{lock}} cargo build -q --release -p desktop --features timing-lab --target-dir target/timing-lab
    rm -rf "$out"
    mkdir -p "$out"
    input='start@400,start@700,a@800,a@950,a@1100,a@1300,a@1500,right@1700+60,right@1800+3,right@1806+45,a@1900+3,a@1960+30,a@2050+3,a@2062+3,a@2074+3,a@2086+3,a@2098+40,b@2200+3,down@2280+30,down@2350+3,a@2353+3,b@2420+50,left@2520+20,a@2540+3,left@2543+20,right@2650+120,a@2700+30,a@2780+3,a@2792+3,right@3000+1500,a@3000-3240/12+4,b@3300+3,a@3400-3600/12+4,b@3650+3,a@3800+3,a@3900-4100/12+4,b@4150+3,a@4250+20,b@4350+40'
    lab() { # NAME MODE LOG FRAMES [ARGS…]
        local name=$1 mode=$2 log=$3 frames=$4
        shift 4
        GBAA_TIMING_LAB=$mode GBAA_TIMING_LAB_LOG="$log" GBAA_TIMING_LAB_STATS="$out/$name.stats" \
            target/timing-lab/release/gbaa-desktop "$rom" --headless --timing exact --frames "$frames" --input "$input" "$@"
    }
    lab train log "$out/train.tsv" {{train}} > /dev/null
    for v in base no-prefetch zero baked table; do
        mode=$v; log="$out/train.tsv"
        [ "$v" = base ] && { mode=log; log="$out/base.tsv"; }
        mkdir -p "$out/$v"
        lab "$v" "$mode" "$log" {{frames}} --script scripts/kirby/timing.lua \
            --frame-hashes "$out/$v.hashes" --wav "$out/$v.wav" \
            --dump-at 6,300,450,720,1000,1330,1650,1760,1990,2110,2400,2600,2800,3000,3300,3700,4100,4500 --dump-dir "$out/$v" > "$out/$v.out"
    done
    target/timing-lab/release/gbaa-timing-report "$out" no-prefetch zero baked table | tee "$out/report.txt"

# Emerald's graphics by fuzzing (gbaa-fuzz, crates/fuzz; docs/research/fuzz-coverage.md): WORKERS for MINUTES, STORY seeding them; then `just fuzz-report`. Needs `just emerald-saves`.
fuzz-coverage name="spike" workers="10" minutes="45" rom=(roms / "Pokemon - Emerald Version.gba") story="":
    #!/usr/bin/env bash
    set -eu
    {{lock}} cargo build -q --release -p fuzz --features provenance --target-dir target/prov
    out=out/fuzz/{{name}}
    rm -rf "$out"
    target/prov/release/gbaa-fuzz run {{quote(rom)}} {{quote(gbaa_data / "saves/emerald/alice.sav")}} "$out" {{ if story == "" { "" } else { quote(story) } }} --workers {{workers}} --minutes {{minutes}}
    just fuzz-report {{name}}

# Kirby & the Amazing Mirror's graphics by fuzzing (crates/fuzz/src/kirby.rs; docs/research/fuzz-coverage.md), scored by the static scan into out/fuzz/NAME.
kirby-fuzz name="kirby" workers="12" minutes="45" rom=(roms / "Kirby & The Amazing Mirror.gba"):
    {{lock}} cargo build -q --release -p fuzz --features provenance --target-dir target/prov
    {{lock}} cargo build -q --release -p assets
    rm -rf out/fuzz/{{name}}
    target/prov/release/gbaa-fuzz run {{quote(rom)}} - out/fuzz/{{name}} --workers {{workers}} --minutes {{minutes}}
    target/release/gbaa-assets scan {{quote(rom)}} out/fuzz/{{name}} --run out/fuzz/{{name}} --curve 300

# The report of a `just fuzz-coverage` run NAME again: out/fuzz/NAME/report.txt and curve.tsv.
fuzz-report name="spike":
    {{lock}} cargo build -q --release -p fuzz --features provenance --target-dir target/prov
    target/prov/release/gbaa-fuzz report out/fuzz/{{name}} {{quote(gbaa_data / "names/pokeemerald.toml")}} {{quote(gbaa_data / "truth/pokeemerald.funcs.tsv")}} {{quote(gbaa_data / "disc/Pokemon - Emerald Version.starts")}}

# Emerald's graphics coverage against pret's files (gbaa-assets coverage, crates/assets/src/coverage.rs) for RUN, a fuzz folder or a route's manifest. Needs `just fetch-pret` and `just pret-names`.
assets-coverage run="out/fuzz/spike":
    {{lock}} cargo build -q --release -p assets
    target/release/gbaa-assets coverage {{quote(gbaa_data / "src/pokeemerald/pokeemerald.gba")}} {{quote(gbaa_data / "src/pokeemerald")}} --names {{quote(gbaa_data / "names/pokeemerald.toml")}} --out "$(if [ -d {{quote(run)}} ]; then echo {{quote(run)}}; else dirname {{quote(run)}}; fi)" --scan $(if [ -d {{quote(run)}} ]; then echo --curve 300; fi) {{quote(run)}}

# The static scan (gbaa-assets scan): every LZ77 blob in ROM; those no RUN reached written as greyscale sheets under OUT/scan/. No pret needed.
assets-scan rom=(gbaa_data / "src/pokeemerald/pokeemerald.gba") out="out/assets/emerald" *runs:
    {{lock}} cargo build -q --release -p assets
    target/release/gbaa-assets scan {{quote(rom)}} {{quote(out)}} {{ if runs == "" { "" } else { "--run " + replace(runs, " ", " --run ") } }}

# The shape of every function's CFG (docs/research/structured-control-flow.md): reducible or not, loops, irreducible regions, jump tables, Ramsey nesting. TRUTH (a disc-truth .funcs.tsv) names the functions listed.
cfg-survey rom truth="":
    #!/usr/bin/env bash
    set -eu
    {{lock}} cargo build -q --release -p codegen --bin gbaa-cfg-survey
    target/release/gbaa-cfg-survey {{quote(join(invocation_directory(), rom))}} {{ if truth == "" { "" } else { quote(join(invocation_directory(), truth)) } }}

# Disassembles LEN bytes at ADDR (gbaa-dis's doc: --arm, --names FILE). Paths are from where it's run. Light.
[no-cd]
[positional-arguments]
dis rom addr *args:
    @{{lock}} cargo build -q --release --manifest-path {{quote(justfile_directory() / "Cargo.toml")}} -p codegen --bin gbaa-dis
    @{{quote(justfile_directory() / "target/release/gbaa-dis")}} "$@"

# Rewrites FILE with the smallest structured function of each shape (gbaa-recompile --snapshots); rerun after a printer change and commit the diff.
snapshots rom=(roms / "Pokemon - Emerald Version.gba") file="mods/emerald/snapshots/emerald.rs":
    {{lock}} cargo build -q --release -p codegen --bin gbaa-recompile
    {{cap}} MemoryMax=8G target/release/gbaa-recompile --snapshots {{quote(rom)}} {{quote(file)}}

# Rewrites FILE with LIST's functions printed readable and named from NAMES (gbaa-recompile --snapshots --readable); rerun after a printer change and commit the diff.
snapshots-readable rom=(roms / "Pokemon - Emerald Version.gba") names=(gbaa_data / "names/pokeemerald.toml") list="mods/emerald/snapshots/emerald-readable.list" file="mods/emerald/snapshots/emerald-readable.rs":
    {{lock}} cargo build -q --release -p codegen --bin gbaa-recompile
    {{cap}} MemoryMax=8G target/release/gbaa-recompile --snapshots {{quote(rom)}} {{quote(file)}} --names {{quote(names)}} --readable {{quote(list)}}

# Builds a generated crate in release into target/recompiled, capped at available - 3 GB (heavy: refuses below GBAA_GEN_NEED_GB, default 4, + 3 available, with exit 75: couldn't run here, not a verdict). FEATURES: e.g. a lift's `guest-pc`.
build-recompiled out features="":
    #!/usr/bin/env bash
    set -eu
    out={{quote(out)}}
    features=({{ if features == "" { "" } else { "--features " + quote(features) } }})
    need=$(( ${GBAA_GEN_NEED_GB:-4} + 3 ))
    avail=$(free -g | awk '/^Mem:/ {print $7}')
    if [ "$avail" -lt "$need" ]; then
        echo "only ${avail} GB available, need ${need} GB to build $out; try again later" >&2
        exit 75
    fi
    # Capped at what was available less 3 GB, no swap: a build that outgrows it is OOM-killed instead of thrashing the machine.
    {{lock}} systemd-run --user --scope -q -p MemoryMax=$(( avail - 3 ))G -p MemorySwapMax=0 cargo build -q --release --manifest-path "$out/Cargo.toml" --target-dir target/recompiled "${features[@]}"

# Builds a recompiled crate (`build-recompiled`) and runs it with gbaa-desktop's arguments, capped at 3 GB of RAM and no swap so a runaway can't take the desktop down.
[positional-arguments]
run-recompiled out *args: (build-recompiled out)
    #!/usr/bin/env bash
    set -eu
    shift
    bin=$(sed -n 's/^name = "\(.*\)"/\1/p' {{quote(out / "Cargo.toml")}} | head -1)
    systemd-run --user --scope -q -p MemoryMax=3G -p MemorySwapMax=0 \
        target/recompiled/release/"$bin" "$@"

# Steam Deck build of a game into out/deck/<name>/ (scripts/deck-package.sh); fails on a library SteamOS lacks or a newer glibc. Heavy.
deck-build rom:
    #!/usr/bin/env bash
    set -eu
    rom={{quote(join(invocation_directory(), rom))}}
    name=$(basename "$rom" .gba | tr 'A-Z' 'a-z' | sed -E 's/[^a-z0-9]+/-/g; s/^-+|-+$//g')
    just recompile "$rom" out/"$name" | grep -v '^  uncovered'
    just build-recompiled out/"$name"
    scripts/deck-package.sh out/deck/"$name" "$name" target/recompiled/release/gbaa-"$name"

# The Deck build's check in an Arch container on a 1280x800 Xvfb screen (scripts/deck-check.sh). SECONDS 30: at 10 Rogue is mid-fade, all black.
deck-check name seconds="30":
    scripts/deck-check.sh out/deck/{{name}} {{seconds}}

# macOS app of a game into out/macos/<name>/, on a Mac only (docs/research/macos-build.md). ICON: a square PNG; FLAGS go to gbaa-recompile. No build lock: run it where nothing else builds.
macos-app rom icon="" *flags:
    #!/usr/bin/env bash
    set -eu
    if [ "$(uname -s)" != Darwin ]; then
        echo "macos-app: builds on a Mac only (docs/research/macos-build.md)" >&2
        exit 1
    fi
    rom={{quote(join(invocation_directory(), rom))}}
    name=$(basename "$rom" .gba | tr 'A-Z' 'a-z' | sed -E 's/[^a-z0-9]+/-/g; s/^-+|-+$//g')
    cargo build -q --release -p codegen --bin gbaa-recompile
    {{cap}} MemoryMax=8G target/release/gbaa-recompile "$rom" out/"$name" {{flags}} | grep -v '^  uncovered'
    rustup target add aarch64-apple-darwin
    # Stripped at link, so the linker's ad hoc signature stays valid.
    MACOSX_DEPLOYMENT_TARGET=11.0 CARGO_PROFILE_RELEASE_STRIP=symbols \
        cargo build -q --release --manifest-path out/"$name"/Cargo.toml \
        --target-dir target/recompiled --target aarch64-apple-darwin
    scripts/macos-package.sh out/macos/"$name" "$name" \
        target/recompiled/aarch64-apple-darwin/release/gbaa-"$name" "$rom" \
        {{quote(if icon == "" { "" } else { join(invocation_directory(), icon) })}}

# Windows .exe of a game, cross-compiled in a podman container, into out/windows/<name>/ (docs/research/windows-build.md). Heavy.
windows-exe rom:
    #!/usr/bin/env bash
    set -eu
    rom={{quote(join(invocation_directory(), rom))}}
    name=$(basename "$rom" .gba | tr 'A-Z' 'a-z' | sed -E 's/[^a-z0-9]+/-/g; s/^-+|-+$//g')
    just recompile "$rom" out/"$name" | grep -v '^  uncovered'
    just windows-image
    need=$(( ${GBAA_GEN_NEED_GB:-4} + 3 ))
    avail=$(free -g | awk '/^Mem:/ {print $7}')
    if [ "$avail" -lt "$need" ]; then
        echo "only ${avail} GB available, need ${need} GB to build $name for Windows; try again later" >&2
        exit 1
    fi
    # Capped as build-recompiled is. Stripped at link; the CMake toolchain
    # file makes SDL3's build target Windows rather than the host.
    {{lock}} podman run --rm --security-opt label=disable \
        --memory $(( avail - 3 ))g --memory-swap $(( avail - 3 ))g \
        -v "$PWD:$PWD" -v "$HOME/.cargo/registry:/opt/cargo/registry" -w "$PWD" \
        -e CARGO_BUILD_JOBS -e RUSTUP_TOOLCHAIN=stable -e CARGO_PROFILE_RELEASE_STRIP=symbols \
        -e CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER=x86_64-w64-mingw32-gcc \
        -e CMAKE_TOOLCHAIN_FILE_x86_64_pc_windows_gnu=/usr/share/mingw/toolchain-mingw64.cmake \
        gbaa-windows cargo build -q --release --manifest-path out/"$name"/Cargo.toml \
        --target-dir target/windows --target x86_64-pc-windows-gnu
    scripts/windows-package.sh out/windows/"$name" "$name" \
        target/windows/x86_64-pc-windows-gnu/release/gbaa-"$name".exe

# The Windows build under Wine against the Linux build along units/NAME.toml (route-check --windows). Writes out/units/NAME-windows/.
windows-check name through="":
    #!/usr/bin/env bash
    set -eu
    just windows-image
    {{lock}} cargo build -q --release -p route-check
    through=(); [ -z {{quote(through)}} ] || through=(--through {{quote(through)}})
    GBAA_DATA={{quote(gbaa_data)}} {{cap}} MemoryMax=8G target/release/route-check --windows units/{{quote(name)}}.toml "${through[@]}"

# The Windows build's container (scripts/windows.Containerfile): MinGW-w64, Rust and Wine. Cached after the first build.
windows-image:
    podman build -q -t gbaa-windows -f scripts/windows.Containerfile scripts > /dev/null

# Recompiled build against --interp for FRAMES frames at TIMING; fails unless the last frame and registers match. PLAY: a changed copy of ROM to play. ARGS go to both runs. Heavy.
[positional-arguments]
recompile-check rom frames="60" timing="exact" play="" *args:
    #!/usr/bin/env bash
    set -eu
    shift $(( $# < 4 ? $# : 4 ))
    rom={{quote(join(invocation_directory(), rom))}}
    name=$(basename "$rom" .gba | tr 'A-Z' 'a-z' | sed -E 's/[^a-z0-9]+/-/g; s/^-+|-+$//g')
    out=out/"$name"
    just recompile "$rom" "$out" --timing {{timing}} | grep -v '^  uncovered'
    play={{ if play == "" { "\"$rom\"" } else { quote(join(invocation_directory(), play)) } }}
    args=("$play" --headless --timing {{timing}} --frames {{frames}} --hash --regs "$@")
    just build-recompiled "$out"
    bin=(systemd-run --user --scope -q -p MemoryMax=3G -p MemorySwapMax=0 target/recompiled/release/gbaa-"$name")
    t0=$(date +%s%N)
    "${bin[@]}" "${args[@]}" --dump "$out/recompiled.png" > "$out/recompiled.txt" 2> "$out/recompiled.log" || { cat "$out/recompiled.log"; exit 1; }
    t1=$(date +%s%N)
    "${bin[@]}" "${args[@]}" --interp --dump "$out/interp.png" > "$out/interp.txt" || { cat "$out/interp.txt"; exit 1; }
    t2=$(date +%s%N)
    cat "$out/recompiled.txt" "$out/recompiled.log"
    echo "host time: recompiled $(( (t1 - t0) / 1000000 )) ms, interpreter $(( (t2 - t1) / 1000000 )) ms"
    if diff "$out/interp.txt" "$out/recompiled.txt"; then
        echo "recompiled matches the interpreter"
    else
        echo "recompiled differs from the interpreter (above: < interp, > recompiled)"
        exit 1
    fi

# The native spike's check (native-spike-check, docs/research/native-agb-spike.md): play and native frame hashes, and a planted store caught. Heavy. Needs `just agb-tests`.
native-spike:
    #!/usr/bin/env bash
    set -eu
    rom={{quote(gbaa_data / "agb/native-spike.gba")}}
    [ -f "$rom" ] || { echo "no $rom: run just agb-tests" >&2; exit 1; }
    mkdir -p out
    just recompile "$rom" out/native-spike --timing exact > out/native-spike.recompile.txt
    just build-recompiled out/native-spike
    {{lock}} cargo build -q --release -p native-spike --features plant --bin native-spike
    cp target/release/native-spike target/release/native-spike-planted
    {{lock}} cargo build -q --release -p native-spike
    target/release/native-spike-check crates/native-spike/check.toml out/native-spike/check \
        target/recompiled/release/gbaa-native-spike "$rom" target/release/native-spike target/release/native-spike-planted

# The native check (route-check --native; docs/native-port-design.md section 7) on three agb programs, planted faults included. Heavy; the last step of `just check`. Needs `just agb-tests`.
native-check:
    #!/usr/bin/env bash
    set -eu
    spike={{quote(gbaa_data / "agb/native-spike.gba")}}
    psg={{quote(gbaa_data / "agb/psg-square.gba")}}
    direct={{quote(gbaa_data / "agb/direct-sound.gba")}}
    for r in "$spike" "$psg" "$direct"; do
        [ -f "$r" ] || { echo "no $r: run just agb-tests" >&2; exit 1; }
    done
    mkdir -p out
    just recompile "$spike" out/native-spike --timing native > out/native-spike.recompile.txt
    just build-recompiled out/native-spike
    just recompile "$psg" out/psg-square --timing native > out/psg-square.recompile.txt
    just build-recompiled out/psg-square
    just recompile "$direct" out/direct-sound --timing native > out/direct-sound.recompile.txt
    just build-recompiled out/direct-sound
    {{lock}} cargo build -q --release -p route-check
    {{lock}} cargo build -q --release -p native-spike --features guest-layout,plant --bin native-spike --bin native-psg-square
    cp target/release/native-spike target/release/native-spike-planted-guest
    cp target/release/native-psg-square target/release/native-psg-square-planted-guest
    {{lock}} cargo build -q --release -p native-spike --features guest-layout --bin native-spike --bin native-psg-square --bin native-direct-sound
    cp target/release/native-spike target/release/native-spike-guest
    {{lock}} cargo build -q --release -p native-spike --bin native-spike
    {{cap}} MemoryMax=8G target/release/route-check --native target/release/native-spike-guest target/recompiled/release/gbaa-native-spike \
        units/native-spike.toml --replaced crates/native-spike/check/native-spike.replaced.toml \
        --packed target/release/native-spike --planted target/release/native-spike-planted-guest
    {{cap}} MemoryMax=8G target/release/route-check --native target/release/native-psg-square target/recompiled/release/gbaa-psg-square \
        units/psg-square.toml --replaced crates/native-spike/check/psg-square.replaced.toml \
        --planted target/release/native-psg-square-planted-guest
    {{cap}} MemoryMax=8G target/release/route-check --native target/release/native-direct-sound target/recompiled/release/gbaa-direct-sound \
        units/direct-sound.toml --replaced crates/native-spike/check/direct-sound.replaced.toml

# Lifts ROM to OUT (gbaa-lift's doc; FLAGS go to it), with its holes file (holes/<name>.toml or mods/<name>/holes.toml), builds it and records the first stop (`just first-stop`). Heavy.
[positional-arguments]
lift rom out="" *flags:
    #!/usr/bin/env bash
    set -eu
    rom={{quote(join(invocation_directory(), rom))}}
    name=$(basename "$rom" .gba | tr '[:upper:]' '[:lower:]')
    out=${2-}
    shift 2 || shift $#
    # --name NAME (for a file name with spaces) names the crate and the holes file.
    prev=""
    for a in "$@"; do [ "$prev" = --name ] && name=$a; prev=$a; done
    out=${out:-out/lift-$name}
    holes=()
    # A game's holes file is game-derived, so it lives in the private mods/<name>/.
    if [ -f "holes/$name.toml" ]; then holes=(--holes "holes/$name.toml")
    elif [ -f "mods/$name/holes.toml" ]; then holes=(--holes "mods/$name/holes.toml"); fi
    # Its helpers declared by example (native/lift-helper-match); a game's are private too.
    if [ -f "helpers/$name.toml" ]; then holes+=(--helpers "helpers/$name.toml")
    elif [ -f "mods/$name/helpers.toml" ]; then holes+=(--helpers "mods/$name/helpers.toml"); fi
    # Its own prototypes, over the names files' (native/lift-proto-overrides); a game's are private.
    if [ -f "protos/$name.toml" ]; then holes+=(--protos "protos/$name.toml")
    elif [ -f "mods/$name/protos.toml" ]; then holes+=(--protos "mods/$name/protos.toml"); fi
    # A commercial game's bars (its lift-check table's, private too): mods/<name>/bars.toml.
    bars=()
    if [ -f "mods/$name/bars.toml" ] && [[ " $* " != *" --bars "* ]]; then bars=(--bars "mods/$name/bars.toml"); fi
    {{lock}} cargo build -q --release -p codegen --bin gbaa-lift --bin gbaa-first-stop
    # A hard hole fails the lift, and the build too (a compile_error! names each).
    lifted=0
    {{cap}} MemoryMax=16G target/release/gbaa-lift "$rom" "$out" "${holes[@]}" "${bars[@]}" "$@" || lifted=$?
    built=0
    just build-recompiled "$out" guest-pc || built=$?
    # Where the built program stops, or that it didn't build: into OUT's report.txt and metrics.toml.
    first=0
    if [ "$built" = 0 ]; then target/release/gbaa-first-stop "$out" || first=$?; else target/release/gbaa-first-stop "$out" --not-built || first=$?; fi
    [ "$built" = 0 ] || exit "$built"
    [ "$lifted" = 0 ] || exit "$lifted"
    exit "$first"

# Lifts ROM with functions of the new lifter's in it (gbaa-read bridge) into OUT, those as a crate in OUT-game; not built; what FORMS (gbaa-read forms) takes, or of that only NAMES. NAME finds the holes file. Goes with today's lifter (#179, #185). Heavy.
[positional-arguments]
lift-new rom forms out name *names:
    #!/usr/bin/env bash
    set -eu
    rom={{quote(join(invocation_directory(), rom))}}
    forms=$2 out=$3 name=$4
    shift 4
    holes=()
    for f in "holes/$name.toml" "mods/$name/holes.toml"; do [ -f "$f" ] && { holes=(--holes "$f"); break; }; done
    for w in helpers protos; do
        for f in "$w/$name.toml" "mods/$name/$w.toml"; do [ -f "$f" ] && { holes+=("--$w" "$f"); break; }; done
    done
    {{lock}} cargo build -q --release -p lifter -p codegen --bin gbaa-read --bin gbaa-lift
    {{cap}} MemoryMax=8G target/release/gbaa-read bridge "$rom" "$@" --forms "$forms" --out "$out-game"
    {{cap}} MemoryMax=16G target/release/gbaa-lift "$rom" "$out" --name "$name" "${holes[@]}" --replace "$out-game/standins.toml"
    # Their crate and ours, each other's.
    cp "$out-game/bridge.rs" "$out/src/bridge.rs"
    echo "mod bridge;" >> "$out/src/main.rs"
    sed -i "s|^\[dependencies\]$|&\ngame = { path = \"$(realpath "$out-game")\" }|; s|^\[features\]$|&\nfill = [\"game/fill\"]|" "$out/Cargo.toml"

# The playthrough cases on NEW (Emerald's, from `just lift-new`) beside today's lift BASE and the ROM, with all of RAM compared (gbaa-play compare-lift --replay; docs/mod-benchmark.md): a byte may differ only if it is from a local that nobody set, which a third build proves. Fails on any other. ARGS: cases, --jobs N. Goes with the bridge. Heavy: three builds of 5 min, then 5 min.
[positional-arguments]
replay new base="out/lift-emerald" *args:
    #!/usr/bin/env bash
    set -eu
    new=$1 base=${2:-out/lift-emerald}
    shift 2 || shift $#
    {{lock}} cargo build -q --release -p play --bin gbaa-play
    {{cap}} MemoryMax=16G target/release/gbaa-play compare-lift --base "$base" --replay "$new" "$@"

# Runs what the new lifter prints for ROM, built by the compiler, beside the trees it was printed from (gbaa-read text; crates/lifter/src/text.rs): a line a function in OUT, `0xADDRESS same N`, `differs: why` or `unseen: why`; fails if one differs. NAMES: only those. Heavy: Kirby 2 min, Emerald 6, 5 GB.
[positional-arguments]
text-check rom out *names:
    #!/usr/bin/env bash
    set -eu
    rom={{quote(join(invocation_directory(), rom))}}
    out=$2
    shift 2
    {{lock}} cargo build -q --release -p lifter --bin gbaa-read
    {{cap}} MemoryMax=8G target/release/gbaa-read text "$rom" "$@" --runs 12 --out "$out"

# Lists the lifted functions that write and read FIELD (gbaa-lift --find; codegen::native::find_field); with --route R --frames A-B, only those that stored to it on that stretch of the route (codegen::native::find_route). FLAGS go to gbaa-lift. Light.
[positional-arguments]
lift-find rom field *flags:
    #!/usr/bin/env bash
    set -eu
    rom={{quote(join(invocation_directory(), rom))}}
    field=$2
    shift 2
    name=$(basename "$rom" .gba | tr '[:upper:]' '[:lower:]')
    prev=""
    for a in "$@"; do [ "$prev" = --name ] && name=$a; prev=$a; done
    holes=()
    if [ -f "holes/$name.toml" ]; then holes=(--holes "holes/$name.toml")
    elif [ -f "mods/$name/holes.toml" ]; then holes=(--holes "mods/$name/holes.toml"); fi
    # Its helpers declared by example (native/lift-helper-match); a game's are private too.
    if [ -f "helpers/$name.toml" ]; then holes+=(--helpers "helpers/$name.toml")
    elif [ -f "mods/$name/helpers.toml" ]; then holes+=(--helpers "mods/$name/helpers.toml"); fi
    # Its own prototypes, over the names files' (native/lift-proto-overrides); a game's are private.
    if [ -f "protos/$name.toml" ]; then holes+=(--protos "protos/$name.toml")
    elif [ -f "mods/$name/protos.toml" ]; then holes+=(--protos "mods/$name/protos.toml"); fi
    {{lock}} cargo build -q --release -p codegen --bin gbaa-lift
    {{cap}} MemoryMax=4G target/release/gbaa-lift "$rom" --find "$field" "${holes[@]}" "$@"

# The per-function check (gbaa-lift --fn-check KEY…; its doc lists FLAGS): each replacement against its lift, from the program's own calls. Heavy.
[positional-arguments]
fn-check rom *flags:
    #!/usr/bin/env bash
    set -eu
    rom={{quote(join(invocation_directory(), rom))}}
    name=$(basename "$rom" .gba | tr '[:upper:]' '[:lower:]')
    shift
    frames=18000
    args=()
    input=()
    while [ $# -gt 0 ]; do
        case "$1" in
            --frames) frames=$2; shift 2 ;;
            --input) input=(--input "$2"); shift 2 ;;
            --name) name=$2; shift 2 ;;
            *) args+=("$1"); shift ;;
        esac
    done
    out=out/fn-check-$name
    holes=()
    if [ -f "holes/$name.toml" ]; then holes=(--holes "holes/$name.toml")
    elif [ -f "mods/$name/holes.toml" ]; then holes=(--holes "mods/$name/holes.toml"); fi
    # Its helpers declared by example (native/lift-helper-match); a game's are private too.
    if [ -f "helpers/$name.toml" ]; then holes+=(--helpers "helpers/$name.toml")
    elif [ -f "mods/$name/helpers.toml" ]; then holes+=(--helpers "mods/$name/helpers.toml"); fi
    # Its own prototypes, over the names files' (native/lift-proto-overrides); a game's are private.
    if [ -f "protos/$name.toml" ]; then holes+=(--protos "protos/$name.toml")
    elif [ -f "mods/$name/protos.toml" ]; then holes+=(--protos "mods/$name/protos.toml"); fi
    {{lock}} cargo build -q --release -p codegen --bin gbaa-lift
    mkdir -p "$out"
    {{cap}} MemoryMax=4G target/release/gbaa-lift "$rom" "$out" --name "fn-check-$name" "${holes[@]}" "${args[@]}" > "$out.lift.txt" || { tail -5 "$out.lift.txt"; exit 1; }
    just build-recompiled "$out" guest-pc
    {{cap}} MemoryMax=3G target/recompiled/release/gbaa-native-fn-check-"$name" --headless --frames "$frames" "${input[@]}"

# A lift mod's frames beside the stock lift's along ROUTE, and the first RAM field it changes with both values (route-check --lift-mod-run), then `just fn-check` of each cut. FLAGS: --set NAME=VALUE (repeatable) also runs the mod with each const NAME set, against the same reference (a switch flipped: on should match stock); --ref DIR2, another mod as the reference in stock's place; --name NAME; the rest go to route-check. PNGs in out/lift-mod-run/<mod>/<route>/. Fails only when something can't build or run. Heavy: three or four generated crates.
[positional-arguments]
lift-mod-run rom dir route *flags:
    #!/usr/bin/env bash
    set -eu
    rom={{quote(join(invocation_directory(), rom))}}
    dir={{quote(join(invocation_directory(), dir))}}
    route={{quote(join(invocation_directory(), route))}}
    shift 3
    # The game's name (its holes file, crate and out folder): --name NAME, else DIR's parent for a
    # mod in mods/<name>/<mod>, else the ROM's file name lowercased. The rest of FLAGS go to route-check.
    name=""
    ref=""
    flags=()
    sets=()
    while [ $# -gt 0 ]; do
        case "$1" in
            --name) name=$2; shift 2 ;;
            --set) sets+=(--set "$2"); shift 2 ;;
            --ref) ref=$(cd {{quote(invocation_directory())}} && realpath -ms "$2"); shift 2 ;;
            *) flags+=("$1"); shift ;;
        esac
    done
    if [ -z "$name" ]; then
        parent=$(dirname "$(realpath -ms "$dir")")
        if [ "$(basename "$(dirname "$parent")")" = mods ]; then name=$(basename "$parent")
        else name=$(basename "$rom" .gba | tr '[:upper:]' '[:lower:]'); fi
    fi
    for d in "$dir" ${ref:+"$ref"}; do
        [ -f "$d/replace.toml" ] || { echo "no $d/replace.toml: cut it with gbaa-lift ROM OUT --cut $d KEY..." >&2; exit 2; }
    done
    holes=()
    if [ -f "holes/$name.toml" ]; then holes=(--holes "holes/$name.toml")
    elif [ -f "mods/$name/holes.toml" ]; then holes=(--holes "mods/$name/holes.toml"); fi
    # Its helpers declared by example (native/lift-helper-match); a game's are private too.
    if [ -f "helpers/$name.toml" ]; then holes+=(--helpers "helpers/$name.toml")
    elif [ -f "mods/$name/helpers.toml" ]; then holes+=(--helpers "mods/$name/helpers.toml"); fi
    # Its own prototypes, over the names files' (native/lift-proto-overrides); a game's are private.
    if [ -f "protos/$name.toml" ]; then holes+=(--protos "protos/$name.toml")
    elif [ -f "mods/$name/protos.toml" ]; then holes+=(--protos "mods/$name/protos.toml"); fi
    out=out/lift-mod-run-$name
    mkdir -p "$out"
    {{lock}} cargo build -q --release -p codegen --bin gbaa-lift
    {{lock}} cargo build -q --release -p route-check
    bin=target/recompiled/release/gbaa-native-"$name"
    progs=()
    # One program: its label, then the lift's flags past the holes.
    side() {
        l=$1; shift
        {{cap}} MemoryMax=16G target/release/gbaa-lift "$rom" "$out/$l" --name "$name-$l" "${holes[@]}" "$@" > "$out/$l.lift.txt" || { tail -5 "$out/$l.lift.txt"; exit 1; }
        # A cut older than this lift's print: say so (a re-cut merges it).
        grep '^gbaa-lift: the cut of' "$out/$l.lift.txt" || true
        just build-recompiled "$out/$l"
        progs+=("$l=$bin-$l")
    }
    if [ -n "$ref" ]; then side ref --replace "$ref/replace.toml"; else side stock; fi
    side mod --replace "$dir/replace.toml"
    [ ${#sets[@]} -eq 0 ] || side set --replace "$dir/replace.toml" "${sets[@]}"
    view=out/lift-mod-run/$(basename "$(realpath -ms "$dir")")/$(basename "$route" .toml)
    GBAA_DATA={{quote(gbaa_data)}} {{cap}} MemoryMax=8G target/release/route-check --lift-mod-run --out "$view" "${progs[@]}" "${flags[@]}" "$route"
    # Each cut against its lift; a difference is the mod's, not a failure.
    just fn-check "$rom" --name "$name" --replace "$dir/replace.toml" --fn-check-cuts > "$out/fn-check.txt" 2>&1 || true
    grep -E '^fn-check:|^ +[A-Za-z]' "$out/fn-check.txt" || true
    grep -q '^fn-check: [0-9]* functions' "$out/fn-check.txt" || { tail -20 "$out/fn-check.txt"; echo "fn-check didn't run: $out/fn-check.txt" >&2; exit 1; }

# Where a built lift stops (gbaa-first-stop's doc): into OUT's report.txt and metrics.toml. A stop isn't a failure. `just lift` ends with it.
first-stop out *args:
    {{lock}} cargo build -q --release -p codegen --bin gbaa-first-stop
    target/release/gbaa-first-stop {{quote(out)}} {{args}}

# The lifter's check (gbaa-lift-check's doc) over crates/codegen/lift-check.toml: bars, the native check, planted controls, packed and dense layouts. ARGS: --only NAME. Heavy: many generated crates; about half an hour.
lift-check *args:
    {{lock}} cargo build -q --release -p route-check
    {{lock}} cargo build -q --release -p codegen --bin gbaa-lift --bin gbaa-lift-check
    {{cap}} MemoryMax=8G target/release/gbaa-lift-check crates/codegen/lift-check.toml --data {{quote(gbaa_data)}} {{args}}

# The lift's metrics against their bars, nothing built (gbaa-lift-check --metrics-only). ARGS: --only NAME, --metric REGEX, --lower-bars. About 15 s.
[positional-arguments]
lift-metrics *args:
    {{lock}} cargo build -q --release -p codegen --bin gbaa-lift --bin gbaa-lift-check
    {{cap}} MemoryMax=4G target/release/gbaa-lift-check crates/codegen/lift-check.toml --data {{quote(gbaa_data)}} --metrics-only "$@"

# The lifts in out/lift-<name> scored against pret (pret-score's doc; crates/pret-score/games.toml). Lift them first, or use `just pret-score-ci`. About 15 s.
[positional-arguments]
pret-score *args:
    {{lock}} cargo build -q --release -p pret-score
    {{cap}} MemoryMax=4G target/release/pret-score --data {{quote(gbaa_data)}} "$@"

# The readable group's CI step: lifts Emerald and Metroid afresh, then `just pret-score` (pret-score --lift); exits 79 when a ROM is missing. About 30 min.
[positional-arguments]
pret-score-ci *args:
    {{lock}} cargo build -q --release -p pret-score -p codegen --bin pret-score --bin gbaa-lift
    {{cap}} MemoryMax=6G target/release/pret-score --data {{quote(gbaa_data)}} --lift "$@"

# The pret-score gate a check runs (pret-gate's doc): Emerald's leftovers at HEAD must fall against the merge-base with origin/main (--need hold: not rise; --kind KIND: only those kinds, and no other may rise past a margin unless --accept KIND=REASON), Metroid's logged and flagged past a rise of 100. Measures HEAD with `just pret-score-ci`, the base from a cache by commit; one row into $WF_STATE_DIR/kept/pret-score-gate.tsv (else out/). About 30 min, 60 on a base miss; 6 GB.
[positional-arguments]
pret-gate *args:
    {{lock}} cargo build -q --release -p pret-score --bin pret-gate
    target/release/pret-gate --data {{quote(gbaa_data)}} "$@"

# A game's native route against a fresh lift, as units/NAME-native.toml's header runs it: `just lift` (its guest-pc build with GBAA_GEN_NEED_GB=NEED: Emerald's is 7, so 10 GB available), the play build at --timing native into out/NAME-play, then route-check --native. Exit 75: no ROM, or too little RAM to build (couldn't run here). Metroid about 6 min, Emerald 25-60. Heavy.
native-route name need="4":
    #!/usr/bin/env bash
    set -eu
    route=units/{{name}}-native.toml
    [ -f "$route" ] || { echo "native-route: no $route" >&2; exit 2; }
    rom=$(sed -n 's/^rom = "\(.*\)"$/\1/p' "$route" | head -1)
    rom=${rom/#\$HOME/$HOME}
    [ -f "$rom" ] || { echo "native-route: no ROM at $rom" >&2; exit 75; }
    GBAA_GEN_NEED_GB={{need}} just lift "$rom" out/lift-{{name}} --name {{name}}
    just recompile "$rom" out/{{name}}-play --timing native --name {{name}}-play
    just build-recompiled out/{{name}}-play
    {{lock}} cargo build -q --release -p route-check
    {{cap}} MemoryMax=8G target/release/route-check --native target/recompiled/release/gbaa-native-{{name}} \
        target/recompiled/release/gbaa-{{name}}-play "$route" --name {{name}}

# `recompile-check`, then the two frame dumps must be byte-identical; prints the guest-cycle split. Heavy.
first-frame rom frames="60" timing="exact":
    #!/usr/bin/env bash
    set -eu
    rom={{quote(join(invocation_directory(), rom))}}
    name=$(basename "$rom" .gba | tr 'A-Z' 'a-z' | sed -E 's/[^a-z0-9]+/-/g; s/^-+|-+$//g')
    just recompile-check "$rom" {{frames}} {{timing}}
    if cmp -s out/"$name"/interp.png out/"$name"/recompiled.png; then
        echo "first frame: identical ($(grep -o 'frame .* hash .*' out/"$name"/recompiled.txt)), out/$name/{interp,recompiled}.png"
    else
        echo "first frame: the PNGs differ (out/$name/{interp,recompiled}.png)"
        exit 1
    fi

# DMA sound, recompiled against --interp: FIFO hashes match, no dropped sample, 280896/period samples a frame from frame 10 (docs/sound-design.md). Heavy.
audio-check rom frames="600":
    {{lock}} cargo build -q --release --manifest-path harness/Cargo.toml
    harness/target/release/gbaa audio-check {{quote(join(invocation_directory(), rom))}} {{quote(frames)}}

# The audio pacing harness (gbaa-desktop --audio-pace) on a ROM's stream at -0.5%, 0 and +0.5% clock drift; fails on an underrun or a queue outside 20-100 ms.
audio-pace rom frames="1200":
    #!/usr/bin/env bash
    set -eu
    rom={{quote(join(invocation_directory(), rom))}}
    {{lock}} cargo build -q --release -p desktop
    for drift in -0.5 0 0.5; do
        systemd-run --user --scope -q -p MemoryMax=3G -p MemorySwapMax=0 \
            target/release/gbaa-desktop "$rom" --headless --timing exact --frames {{frames}} --audio-pace "$drift"
    done

# ROM in a window with sound, in a private `cu session` whose sound goes to its cu-silent sink, never the speakers; fails unless samples were delivered. Needs `cu`.
audio-window rom frames="600":
    #!/usr/bin/env bash
    set -eu
    rom={{quote(join(invocation_directory(), rom))}}
    {{lock}} cargo build -q --release -p desktop
    s=gbaa-audio-$$
    cu session new "$s" --fresh-profile > /dev/null
    trap 'cu session kill "$s" > /dev/null' EXIT
    eval "$(cu session env "$s")"
    # Without these the sound would reach june's speakers.
    [ "${PIPEWIRE_NODE:-}" = cu-silent ] && [ "${PULSE_SINK:-}" = cu-silent ] \
        || { echo "the session's sound isn't routed to cu-silent; not running" >&2; exit 1; }
    log=$(mktemp)
    systemd-run --user --scope -q -p MemoryMax=3G -p MemorySwapMax=0 \
        target/release/gbaa-desktop "$rom" --frames {{frames}} > "$log" &
    pid=$!
    # And check where the stream really went: stop it unless every
    # gbaa-desktop stream is on cu-silent (the ALSA plugin's streams don't
    # say which process they're from, so another gbaa-desktop elsewhere
    # fails this too).
    silent=$(pactl list short sinks | awk '$2 == "cu-silent" { print $1 }')
    sink=
    for _ in $(seq 50); do
        sink=$(pactl list sink-inputs | awk '/^\tSink:/ { s = $2 } /node.name = "alsa_playback.gbaa-desktop"/ { print s }' | sort -u | paste -sd,)
        [ -n "$sink" ] || ! kill -0 "$pid" 2> /dev/null && break
        sleep 0.1
    done
    if [ -z "$silent" ] || [ "$sink" != "$silent" ]; then
        kill "$pid" 2> /dev/null || true
        echo "the sound went to sink '$sink', not cu-silent ($silent); stopped" >&2
        cat "$log"
        exit 1
    fi
    wait "$pid" || { cat "$log"; exit 1; }
    out=$(cat "$log")
    echo "$out (sink $sink, cu-silent)"
    n=$(sed -n 's/^audio: \([0-9]*\) samples delivered.*/\1/p' <<< "$out")
    [ "${n:-0}" -gt 0 ] || { echo "no sound delivered" >&2; exit 1; }

# SingleStepTests and random sequences through generated Rust against the interpreter (gbaa-recompile --sst). ARGS: --readable. Heavy. Needs `just fetch-tests`.
sst-gen per_file="500" seqs="4000" *args:
    {{lock}} cargo build -q --release -p codegen --bin gbaa-recompile
    {{cap}} MemoryMax=8G target/release/gbaa-recompile --sst out/sst-gen {{per_file}} {{seqs}} {{args}}
    just run-recompiled out/sst-gen

# ROM against mGBA for FRAMES frames (mgba-dump); fails unless the last frames' hashes match, but for crates/mgba-dump/known-mismatches.tsv. Writes out/mgba-diff/<name>/ on a mismatch.
mgba-diff rom frames input="":
    #!/usr/bin/env bash
    set -eu
    rom={{quote(join(invocation_directory(), rom))}}
    name=$(basename "$rom" .gba | tr 'A-Z' 'a-z' | sed -E 's/[^a-z0-9]+/-/g; s/^-+|-+$//g')
    [ -n "$name" ] || { echo "no name for $rom" >&2; exit 2; }
    scripts/fetch-mgba.sh > /dev/null
    {{lock}} cargo build -q --release -p mgba-dump -p desktop
    out=out/mgba-diff/"$name"
    rm -rf "$out"
    mkdir -p "$out"
    args=("$rom" --frames {{frames}} --hash)
    [ -z {{quote(input)}} ] || args+=(--input {{quote(input)}})
    theirs=$(target/release/mgba-dump "${args[@]}" --dump "$out/mgba.png")
    ours=$(target/release/gbaa-desktop "${args[@]}" --headless --timing exact --dump "$out/ours.png")
    # A known entry's issue and reason, and both hashes when it was listed.
    entry() { awk -F'\t' -v n="$name" -v f={{frames}} "\$1 == n && \$2 == f { print $1 }" crates/mgba-dump/known-mismatches.tsv; }
    known=$(entry '$5 " " $6')
    expect=$(entry '"frame " $2 " hash " $3 " / frame " $2 " hash " $4')
    if [ "$theirs" = "$ours" ]; then
        rm -rf "$out"
        if [ -n "$known" ]; then
            echo "$name: matches mGBA ($ours) but is listed as a known mismatch ($known): remove its line from crates/mgba-dump/known-mismatches.tsv"
            exit 1
        fi
        echo "$name: matches mGBA ($ours)"
        exit 0
    fi
    pixels=$(target/release/png-diff "$out/mgba.png" "$out/ours.png" "$out/diff.png" || true)
    if [ -n "$known" ] && [ "$theirs / $ours" = "$expect" ]; then
        echo "$name: known mismatch, $pixels ($known; $out/diff.png)"
        exit 0
    fi
    if [ -n "$known" ]; then
        echo "$name: known mismatch ($known), but a frame changed: mgba / ours were $expect when listed, now $theirs / $ours ($out/{mgba,ours,diff}.png)"
        exit 1
    fi
    echo "$name: differs from mGBA, $pixels (mgba $theirs, ours $ours; $out/{mgba,ours,diff}.png)"
    exit 1

# mgba-diff on milestone 3's ten ROMs: jsmolka's five tests at 300 frames, the three ppu tests at 60, june's first-frame ROM at 60 and the agb sprite example at 120. Fails if any fails. Needs `just fetch-tests` and `just agb-build`'s first-frame ROM.
mgba-oracle:
    #!/usr/bin/env bash
    set -u
    t={{quote(gbaa_data / "gba-tests")}}
    roms=("$t"/{arm/arm,thumb/thumb,memory/memory,bios/bios,nes/nes}.gba:300
        "$t"/ppu/{hello,shades,stripes}.gba:60
        {{quote(gbaa_data / "agb/gba-cart1.gba")}}:60
        {{quote(gbaa_data / "tools/obj-sprites/obj-sprites.gba")}}:120)
    status=0
    for r in "${roms[@]}"; do
        just mgba-diff "${r%:*}" "${r##*:}" || status=1
    done
    exit $status

# Sound against mGBA: the FIFO and PSG dumps must be byte-identical. Compare from STATE, an mGBA state: from reset agb's boot runs faster in ours.
mgba-audio-diff rom frames state="":
    {{lock}} cargo build -q --release --manifest-path harness/Cargo.toml
    harness/target/release/gbaa mgba-audio-diff {{quote(join(invocation_directory(), rom))}} {{quote(frames)}} {{ if state == "" { "" } else { quote(join(invocation_directory(), state)) } }}

# Loudness against mGBA over frames FROM-TO (`loudness`): peak, RMS, LUFS. WAVs in out/audio-loudness/<name>/.
audio-loudness rom from to input="":
    #!/usr/bin/env bash
    set -eu
    rom={{quote(join(invocation_directory(), rom))}}
    name=$(basename "$rom" .gba | tr 'A-Z' 'a-z' | sed -E 's/[^a-z0-9]+/-/g; s/^-+|-+$//g')
    [ -n "$name" ] || { echo "no name for $rom" >&2; exit 2; }
    scripts/fetch-mgba.sh > /dev/null
    {{lock}} cargo build -q --release -p mgba-dump -p desktop
    out=out/audio-loudness/"$name"
    rm -rf "$out"
    mkdir -p "$out"
    args=("$rom" --frames {{to}})
    [ -z {{quote(input)}} ] || args+=(--input {{quote(input)}})
    target/release/mgba-dump "${args[@]}" --wav "$out/mgba.wav"
    target/release/gbaa-desktop "${args[@]}" --headless --timing exact --wav "$out/ours.wav" > "$out/ours.txt" 2> "$out/ours.err" || { cat "$out/ours.err"; exit 1; }
    target/release/loudness "$out/mgba.wav" "$out/ours.wav" --frames {{from}}..{{to}}

# mgba-dump linked to BizHawk 2.9's mGBA, for replaying its movies (`--bk2`; mgba-dump's doc), built in target/mgba-tas.
[positional-arguments]
mgba-dump-tas *args:
    #!/usr/bin/env bash
    set -eu
    scripts/fetch-mgba.sh tas > /dev/null
    GBAA_MGBA=mgba-tas {{lock}} cargo build -q --release -p mgba-dump --target-dir target/mgba-tas
    target/mgba-tas/release/mgba-dump "$@"

# The PSG square channels' check: `mgba-audio-diff` on agb/psg-square from mGBA's state after frame 1. The last V-blank must lie in the first half of a 1024-cycle sampling period (119 does), or ours ends one PSG sample later.
psg-square frames="119":
    {{lock}} cargo build -q --release --manifest-path harness/Cargo.toml
    harness/target/release/gbaa audio-suite psg-square {{quote(frames)}}

# The PSG wave and noise channels' check: as `just psg-square`, on agb/psg-wave-noise.
psg-wave-noise frames="119":
    {{lock}} cargo build -q --release --manifest-path harness/Cargo.toml
    harness/target/release/gbaa audio-suite psg-wave-noise {{quote(frames)}}

# Files on disk with no source or copy in git: how many, and which (exit 1 if any).
rebuildable:
    #!/usr/bin/env bash
    set -eu
    {{lock}} cargo build -q --release -p route-check
    missing=0
    GBAA_DATA={{quote(gbaa_data)}} target/release/route-check --missing units/*.toml || missing=1
    untracked=$(git ls-files --others --exclude-standard)
    [ -z "$untracked" ] || { echo "untracked (commit or ignore before landing):"; echo "$untracked"; }
    [ "$missing" -eq 0 ]

# One unit's route check (route-check on units/NAME.toml, to THROUGH): mGBA, the interpreter and the recompiled build from empty outputs. Exit 75: couldn't run here. Heavy.
unit name through="":
    #!/usr/bin/env bash
    set -eu
    scripts/fetch-mgba.sh > /dev/null || { echo "unit {{name}}: could not run: fetch-mgba.sh failed"; exit 75; }
    {{lock}} cargo build -q --release -p mgba-dump -p desktop -p route-check \
        || { echo "unit {{name}}: could not run: building the runners failed"; exit 75; }
    through=(); [ -z {{quote(through)}} ] || through=(--through {{quote(through)}})
    GBAA_DATA={{quote(gbaa_data)}} {{cap}} MemoryMax=8G target/release/route-check units/{{quote(name)}}.toml "${through[@]}"

# Our save states: K frames from a state saved at N must hash as straight through, interpreted and recompiled. FLAGS go to gbaa-recompile. Heavy.
own-state-check rom n k input="" flags="":
    #!/usr/bin/env bash
    set -eu
    rom={{quote(join(invocation_directory(), rom))}}
    n={{quote(n)}} k={{quote(k)}} input={{quote(input)}} flags={{quote(flags)}}
    game=$(basename "$rom" .gba | tr 'A-Z' 'a-z' | sed -E 's/[^a-z0-9]+/-/g; s/^-+|-+$//g')
    # A build with FLAGS gets its own crate, out/<game>-<FLAGS as letters and dashes>.
    [ -z "$flags" ] || game="$game-$(echo "$flags" | tr -cs 'a-z0-9' '-' | sed -E 's/^-+|-+$//g')"
    out=out/own-state-check/"$game-$n"
    rm -rf "$out" && mkdir -p "$out"
    fail() { echo "own-state-check $game: FAIL: $*"; exit 1; }
    {{lock}} cargo build -q --release -p desktop
    just recompile "$rom" out/"$game" --timing exact $flags > "$out/recompile.txt" 2>&1 || { tail "$out/recompile.txt"; fail "recompiling failed"; }
    just build-recompiled out/"$game"
    cap=(systemd-run --user --scope -q -p MemoryMax=3G -p MemorySwapMax=0)
    for build in interp recompiled; do
        bin=target/release/gbaa-desktop
        [ $build = interp ] || bin=target/recompiled/release/gbaa-"$game"
        state="$out/$build-at-$n.state"
        first=("$rom" --headless --timing exact --frames $((n + k)) --state-out "$state" --state-at "$n" --frame-hashes "$out/$build-straight.txt")
        [ -z "$input" ] || first+=(--input "$input")
        "${cap[@]}" "$bin" "${first[@]}" > /dev/null 2> "$out/$build-straight.log" \
            || { cat "$out/$build-straight.log"; fail "$build: the first run exited with an error"; }
        "${cap[@]}" "$bin" "$rom" --headless --timing exact --frames "$k" --state "$state" --frame-hashes "$out/$build-resumed.txt" \
            > /dev/null 2> "$out/$build-resumed.log" || { cat "$out/$build-resumed.log"; fail "$build: the run from the state exited with an error"; }
        tail -n "$k" "$out/$build-straight.txt" > "$out/$build-want.txt"
        awk -v n="$n" '{ $2 += n; print }' "$out/$build-resumed.txt" > "$out/$build-got.txt"
        diff "$out/$build-want.txt" "$out/$build-got.txt" > "$out/$build.diff" \
            || fail "$build: from the state, $(grep -c '^>' "$out/$build.diff") of $k frames differ; first: $(grep -m1 '^>' "$out/$build.diff")"
        echo "$build: frames $((n + 1))-$((n + k)) match ($(sort -u "$out/$build-want.txt" | awk '{print $4}' | sort -u | wc -l) distinct frames)"
    done
    cmp -s "$out/interp-want.txt" "$out/recompiled-want.txt" || echo "note: the interpreter and the recompiled build draw different frames (not this check's concern)"
    echo "own-state-check $game: pass (state at $n, $(stat -c %s "$out/recompiled-at-$n.state") bytes; $k frames from it hash as straight through)"

# Rewind: K frames rewound at N must show every frame as the straight run drew it, interpreted and recompiled. Heavy.
rewind-check rom n k input="":
    #!/usr/bin/env bash
    set -eu
    rom={{quote(join(invocation_directory(), rom))}}
    n={{quote(n)}} k={{quote(k)}} input={{quote(input)}}
    game=$(basename "$rom" .gba | tr 'A-Z' 'a-z' | sed -E 's/[^a-z0-9]+/-/g; s/^-+|-+$//g')
    out=out/rewind-check/"$game-$n"
    rm -rf "$out" && mkdir -p "$out"
    fail() { echo "rewind-check $game: FAIL: $*"; exit 1; }
    [ "$k" -le "$n" ] || fail "can't rewind $k frames from frame $n"
    {{lock}} cargo build -q --release -p desktop
    just recompile "$rom" out/"$game" --timing exact > "$out/recompile.txt" 2>&1 || { tail "$out/recompile.txt"; fail "recompiling failed"; }
    just build-recompiled out/"$game"
    cap=(systemd-run --user --scope -q -p MemoryMax=3G -p MemorySwapMax=0)
    for build in interp recompiled; do
        bin=target/release/gbaa-desktop
        [ $build = interp ] || bin=target/recompiled/release/gbaa-"$game"
        args=("$rom" --headless --timing exact --frames $((n + k)))
        [ -z "$input" ] || args+=(--input "$input")
        "${cap[@]}" "$bin" "${args[@]}" --frame-hashes "$out/$build-straight.txt" > /dev/null 2> "$out/$build-straight.log"             || { cat "$out/$build-straight.log"; fail "$build: the straight run exited with an error"; }
        "${cap[@]}" "$bin" "${args[@]}" --rewind "$n+$k" --frame-hashes "$out/$build-rewound.txt" > /dev/null 2> "$out/$build-rewound.log"             || { cat "$out/$build-rewound.log"; fail "$build: the rewound run exited with an error"; }
        lines=$(wc -l < "$out/$build-rewound.txt")
        [ "$lines" -eq $((n + 3 * k)) ] || fail "$build: the rewound run showed $lines frames, not $((n + 3 * k))"
        bad=$(awk 'NR == FNR { h[$2] = $4; next } h[$2] != $4 { print; exit }' "$out/$build-straight.txt" "$out/$build-rewound.txt")
        [ -z "$bad" ] || fail "$build: frame $(echo "$bad" | cut -d' ' -f2) after rewinding draws $(echo "$bad" | cut -d' ' -f4), straight through $(grep "^frame $(echo "$bad" | cut -d' ' -f2) " "$out/$build-straight.txt" | cut -d' ' -f4)"
        echo "$build: $lines frames shown, all as straight through ($(sed -n "$((n + 1)),$((n + k))p" "$out/$build-straight.txt" | awk '{print $4}' | sort -u | wc -l) distinct in the $k after $n); $(grep -o 'rewind: .*' "$out/$build-rewound.log")"
    done
    echo "rewind-check $game: pass (rewound $k frames at $n, ran on to $((n + k)))"

# mGBA's save states: K frames from mGBA's state at N must draw what N+K from reset do, in mGBA, the interpreter and the recompiled build. Heavy.
savestate-check rom n k:
    #!/usr/bin/env bash
    set -eu
    rom={{quote(join(invocation_directory(), rom))}}
    n={{quote(n)}} k={{quote(k)}}
    game=$(basename "$rom" .gba | tr 'A-Z' 'a-z' | sed -E 's/[^a-z0-9]+/-/g; s/^-+|-+$//g')
    out=out/savestate-check/"$game"
    rm -rf "$out" && mkdir -p "$out"
    fail() { echo "savestate-check $game: FAIL: $*"; exit 1; }
    scripts/fetch-mgba.sh > /dev/null
    {{lock}} cargo build -q --release -p mgba-dump -p desktop
    cap=(systemd-run --user --scope -q -p MemoryMax=3G -p MemorySwapMax=0)
    state="$out/at-$n.ss"
    "${cap[@]}" target/release/mgba-dump "$rom" --frames "$n" --save-state "$state" > /dev/null
    hash() { "${cap[@]}" "$@" --hash | head -1 | cut -d' ' -f4; }
    straight=$(hash target/release/mgba-dump "$rom" --frames $((n + k)))
    resumed=$(hash target/release/mgba-dump "$rom" --frames "$k" --state "$state")
    [ "$straight" = "$resumed" ] || fail "mGBA from the state draws $resumed, straight through $straight"
    ours=$(hash target/release/gbaa-desktop "$rom" --headless --timing exact --frames $((n + k)))
    [ "$ours" = "$straight" ] || fail "our interpreter draws $ours at frame $((n + k)) and mGBA $straight: pick a ROM and frames they agree on"
    args=("$rom" --headless --timing exact --frames "$k" --state "$state" --hash --regs)
    "${cap[@]}" target/release/gbaa-desktop "${args[@]}" --dump "$out/interp.png" > "$out/interp.txt" \
        || fail "the interpreter exited with an error ($(tail -1 "$out/interp.txt"))"
    from=$(head -1 "$out/interp.txt" | cut -d' ' -f4)
    [ "$from" = "$straight" ] || fail "our interpreter from the state draws $from, straight through $straight"
    just recompile "$rom" out/"$game" --timing exact > "$out/recompile.txt" 2>&1 || { tail "$out/recompile.txt"; fail "recompiling failed"; }
    just build-recompiled out/"$game"
    "${cap[@]}" target/recompiled/release/gbaa-"$game" "${args[@]}" --dump "$out/recompiled.png" \
        > "$out/recompiled.txt" 2> "$out/recompiled.log" || { cat "$out/recompiled.log"; fail "the recompiled build exited with an error"; }
    diff "$out/interp.txt" "$out/recompiled.txt" || fail "recompiled from the state differs from the interpreter (< interp, > recompiled)"
    cmp -s "$out/interp.png" "$out/recompiled.png" || fail "the recompiled PNG differs from the interpreter's"
    echo "savestate-check $game: pass (state at $n, then $k frames: hash $straight in mGBA, the interpreter and recompiled, as $((n + k)) from reset)"

# The Lua host's checks (crates/desktop/tests/script_*.rs, run --ignored): the Emerald fixture and pokemon.lua, sockets, breakpoints (on BIN if given), canvas demos.
script-check rom=(roms / "Pokemon - Emerald Version.gba") bin="":
    scripts/fetch-mgba.sh > /dev/null
    {{lock}} cargo test -q --release -p desktop --test script_emerald --test script_sockets --test script_breakpoints --test script_canvas --no-run
    GBAA_SCRIPT_ROM={{quote(rom)}} GBAA_SCRIPT_MGBA={{quote(gbaa_data / "tools/mgba/src")}} GBAA_SCRIPT_DEMOS={{quote(gbaa_data / "tools/mgba-demos")}} GBAA_SCRIPT_BIN={{quote(if bin == "" { "" } else { absolute_path(bin) })}} cargo test -q --release -p desktop --test script_emerald --test script_sockets --test script_breakpoints --test script_canvas -- --ignored

# Writes the link tests' alice.sav and bob.sav into $GBAA_DATA/saves/emerald (crates/emerald-save). About 20 s.
emerald-saves rom=(roms / "Pokemon - Emerald Version.gba"):
    {{lock}} cargo build -q --release -p emerald-save
    target/release/emerald-save {{quote(rom)}} {{quote(gbaa_data / "saves/emerald")}}

# A Kaizo Ironmon Emerald via the Universal Pokemon Randomizer ZX (docs/research/randomized-roms.md): $GBAA_DATA/randomized/emerald-kaizo.gba. Needs java.
randomize-emerald rom=(roms / "Pokemon - Emerald Version.gba"):
    #!/usr/bin/env bash
    set -eu
    upr={{quote(gbaa_data / "tools/upr-zx-4.6.1")}}
    out={{quote(gbaa_data / "randomized")}}
    mkdir -p "$upr" "$out"
    if [ ! -f "$upr/unz/PokeRandoZX.jar" ]; then
        curl -sSL -o "$upr/PokeRandoZX-v4_6_1.zip" https://github.com/Ajarmar/universal-pokemon-randomizer-zx/releases/download/v4.6.1/PokeRandoZX-v4_6_1.zip
        echo "26051fe8a6665ea0582dfcd4d1c3e4889da42a2f731f5fc530fff0cb691a43fd  $upr/PokeRandoZX-v4_6_1.zip" | sha256sum -c --quiet
        unzip -o -q "$upr/PokeRandoZX-v4_6_1.zip" -d "$upr/unz"
    fi
    # A .rnqs file: the settings version (321, 4.6.0) and the string's length, big-endian, then the string without its "321".
    rnqs() { local n=${#1}; printf "$(printf '\\x%02x' 0 0 1 65 $((n>>24&255)) $((n>>16&255)) $((n>>8&255)) $((n&255)))%s" "$1"; }
    rnqs 'AAgEAQT8AP8AAgEEAAEeRAABFAAAFABABAABAAAAAAAAAAAAuAS4AQAICTIGBAAyAAIAC0VtZXJhbGQgKFUpunJmsePDOIo=' > "$upr/boost60.rnqs"
    rnqs 'WRIEEjL8AP8AAgGRAAKeBhsECQEAFAACCQAuEgAAAAAABBC45ATkAYYICTIGBAIyAAUYC0VtZXJhbGQgKFUpY5koIePDOIo=' > "$upr/kaizo.rnqs"
    upr_run() { {{cap}} MemoryMax=5G java -Xmx4608M -jar "$upr/unz/PokeRandoZX.jar" cli -s "$1" -i "$2" -o "$3" -l 2>&1 | grep -v 'older randomizer version\|attempt to open it anyway\|re-save your settings'; }
    upr_run "$upr/boost60.rnqs" {{quote(rom)}} "$out/emerald-boost60.gba"
    upr_run "$upr/kaizo.rnqs" "$out/emerald-boost60.gba" "$out/emerald-kaizo.gba"
    grep -m1 'Random Seed' "$out/emerald-kaizo.gba.log"
    sha1sum "$out/emerald-kaizo.gba"

# Story-point saves along Emerald's main story (crates/emerald-save/story.toml) into $GBAA_DATA/saves/emerald/story/. Needs `just emerald-saves` and `just fetch-pret`.
emerald-story rom=(roms / "Pokemon - Emerald Version.gba"):
    {{lock}} cargo build -q --release -p emerald-save
    target/release/emerald-story {{quote(rom)}} {{quote(gbaa_data / "src/pokeemerald")}} crates/emerald-save/story.toml {{quote(gbaa_data / "saves/emerald/alice.sav")}} {{quote(gbaa_data / "saves/emerald/story")}}

# Story states from TASVideos movie 6182, replayed by `just mgba-dump-tas` on the owner's BIOS dump, a state every EVERY frames. About half an hour.
emerald-tas every="100000" rom=(roms / "Pokemon - Emerald Version.gba"):
    #!/usr/bin/env bash
    set -eu
    bk2={{quote(gbaa_data / "tas/6182.zip")}}
    bios={{quote(gbaa_data / "bios/gba_bios.bin")}}
    out={{quote(gbaa_data / "saves/emerald/story")}}
    [ -e "$bios" ] || { echo "no $bios: the owner's BIOS dump" >&2; exit 2; }
    mkdir -p "$(dirname "$bk2")" "$out"
    [ -e "$bk2" ] || curl -sfL -o "$bk2" 'https://tasvideos.org/6182M?handler=Download'
    echo "6718d8f577108ec276473ccc6313b9a65978dfb5e3e9a3104aaa95554d5d1cac  $bk2" | sha256sum -c --quiet
    # TASVideos serves a zip holding the .bk2, itself a zip.
    tmp=$(mktemp -d); trap 'rm -rf "$tmp"' EXIT
    unzip -p "$bk2" '*.bk2' > "$tmp/movie.bk2"
    log="$tmp/input.txt"
    unzip -p "$tmp/movie.bk2" 'Input Log.txt' > "$log"
    frames=$(grep -c '^|' "$log")
    rm -f "$out"/state-*.ss
    just mgba-dump-tas {{quote(rom)}} --frames "$frames" --bk2 "$log" --bios "$bios" --save-state-at "$(seq -s, {{every}} {{every}} "$frames")" --state-dir "$out"
    {{lock}} cargo build -q --release -p fuzz
    target/release/gbaa-fuzz story "$out"

# Two Emeralds on one cable to the Trade Center, twice (emerald-link's doc). Needs `just emerald-saves`. About a minute.
emerald-link rom=(roms / "Pokemon - Emerald Version.gba") *args:
    {{lock}} cargo build -q --release -p emerald-save
    target/release/emerald-link {{quote(rom)}} {{quote(gbaa_data / "saves/emerald")}} {{args}}

# Two Emeralds with wireless adapters trade in the Union Room, twice (emerald-wireless's doc). Needs `just emerald-saves`. About 4 minutes.
emerald-wireless rom=(roms / "Pokemon - Emerald Version.gba") *args:
    {{lock}} cargo build -q --release -p emerald-save
    target/release/emerald-wireless {{quote(rom)}} {{quote(gbaa_data / "saves/emerald")}} {{args}}

# emerald-wireless's trade, each Emerald its own process, the radio a gbaa-server room's, through PROFILE (emerald-wireless --net). About 3 minutes.
emerald-radio profile="calm" rom=(roms / "Pokemon - Emerald Version.gba") *args:
    {{lock}} cargo build -q --release -p emerald-save
    target/release/emerald-wireless {{quote(rom)}} {{quote(gbaa_data / "saves/emerald")}} --net {{profile}} {{args}}

# Two linked Emeralds into the Trade Center, straight and as a rollback session on a simulated network (emerald-netplay's doc). About 90 s.
emerald-netplay rom=(roms / "Pokemon - Emerald Version.gba") *args:
    {{lock}} cargo build -q --release -p emerald-save
    target/release/emerald-netplay {{quote(rom)}} {{quote(gbaa_data / "saves/emerald")}} {{args}}

# Two rollback peers over UDP through a proxy following PROFILE (gbaa-pingsim run; its doc lists ARGS). About 15 s.
ping-sim profile="rough" *args:
    {{lock}} cargo build -q --release -p netplay --bin gbaa-pingsim
    target/release/gbaa-pingsim run crates/netplay/profiles/{{profile}}.toml {{args}}

# Peers play by rollback through gbaa-server's rooms, each via a PROFILE proxy (gbaa-pingsim room). --server ADDR uses that server. About 15 s.
room-sim profile="calm" *args:
    {{lock}} cargo build -q --release -p netplay --bin gbaa-pingsim
    target/release/gbaa-pingsim room crates/netplay/profiles/{{profile}}.toml {{args}}

# Two gbaa-desktop netplay windows on ROM through a local server and a PROFILE proxy, to feel it; --headless --paced for numbers (gbaa-pingsim desktop's doc lists ARGS).
rollback-feel profile="wander" rom=(roms / "Kirby & The Amazing Mirror.gba") *args:
    {{lock}} cargo build -q --release -p netplay --bin gbaa-pingsim -p desktop --bin gbaa-desktop
    target/release/gbaa-pingsim desktop crates/netplay/profiles/{{profile}}.toml {{quote(rom)}} -- {{args}}

# The feel sim (gbaa-pingsim feel; netplay::feel): what each netplay window shows, in simulated time through PROFILE. Its budgets are `cargo test -p netplay feel`.
rollback-feel-sim profile="fly" *args:
    {{lock}} cargo build -q --release -p netplay --bin gbaa-pingsim
    target/release/gbaa-pingsim feel crates/netplay/profiles/{{profile}}.toml {{args}}

# gbaa-server on fly.io (deploy/fly/): one machine, rooms on UDP 7374, no volume. fly-setup once (billed: the dedicated IPv4 public UDP needs), fly-deploy after any server change.
fly-setup:
    fly ips list -a gbaa-server | grep -q 'v4.*dedicated' || fly ips allocate-v4 -a gbaa-server -y

# --ha=false: rooms live in one process's memory, so a second machine behind the same IPv4 could split a room's players. Without it, a deploy onto an app with no machines makes two.
fly-deploy:
    fly deploy --config deploy/fly/fly.toml --remote-only --ha=false .

# The fly machine is stopped between june's playtests (june, 2026-10-27): fly-up before playing or before a unit's test that needs it, fly-down after. Stopped, the IPv4 is still billed and kept, so the address stays 37.16.3.41.
fly-up:
    fly machine list -a gbaa-server -q | xargs -r fly machine start -a gbaa-server

fly-down:
    fly machine list -a gbaa-server -q | xargs -r fly machine stop -a gbaa-server

# Two linked Emeralds in gbaa-desktop --link trade their first Pokémon (emerald-trade's doc). About a minute.
emerald-trade rom=(roms / "Pokemon - Emerald Version.gba") *args:
    {{lock}} cargo build -q --release -p emerald-save -p desktop
    target/release/emerald-trade target/release/gbaa-desktop {{quote(rom)}} {{quote(gbaa_data / "saves/emerald")}} {{args}}

# The same trade between two gbaa-desktop netplay processes through PROFILE (emerald-trade --netplay). About two minutes.
emerald-netplay-trade profile="calm" rom=(roms / "Pokemon - Emerald Version.gba") *args:
    {{lock}} cargo build -q --release -p emerald-save -p desktop
    target/release/emerald-trade target/release/gbaa-desktop {{quote(rom)}} {{quote(gbaa_data / "saves/emerald")}} --netplay --profile crates/netplay/profiles/{{profile}}.toml {{args}}

# What blocks a native build of ROM (gbaa-holes's doc lists ARGS; --holes FILE: the game's mods/<game>/holes.toml). One to four minutes a game; capped at 3 GB.
[positional-arguments]
holes rom *args:
    {{lock}} cargo build -q --release -p hole-report
    {{cap}} MemoryMax=3G target/release/gbaa-holes "$@"

# libgcc's double multiply and divide in ROM against runtime::softfloat (gbaa-softfloat-check). About 2 s. Light.
[positional-arguments]
softfloat-check rom *args:
    {{lock}} cargo build -q --release -p hole-report --bin gbaa-softfloat-check
    target/release/gbaa-softfloat-check "$@"

# The hole report over holes/corpus.toml, one table (gbaa-holes --corpus; corpus.rs). ARGS: --out, --against, --only, --cover, --from, and holes flags. Run it as a job (`gbaa job start --memory-max 6G --slot heavy -- just holes-all …`).
[positional-arguments]
holes-all *args:
    {{lock}} cargo build -q --release -p hole-report
    {{cap}} MemoryMax=3G target/release/gbaa-holes --corpus holes/corpus.toml --roms {{quote(roms)}} "$@"

# Each corpus game through the hole report, its play build and its lift (gbaa-holes --nightly; nightly.rs); fails when a game got worse. Hours: `gbaa job start --memory-max 6G --slot heavy -- just nightly`.
[positional-arguments]
nightly *args:
    {{lock}} cargo build -q --release -p hole-report
    {{cap}} MemoryMax=6G target/release/gbaa-holes --nightly holes/corpus.toml --roms {{quote(roms)}} "$@"

# Emerald's ten hand-lifted functions (mods/emerald/native-ten/, private) against the interpreter (crates/native-fn-diff). About 30 s; capped at 3 GB.
[positional-arguments]
native-ten rom=(gbaa_data / "src/pokeemerald/pokeemerald.gba"):
    {{lock}} cargo build -q --release -p native-fn-diff --features emerald
    systemd-run --user --scope -q -p MemoryMax=3G -p MemorySwapMax=0 target/release/native-ten "$1"
