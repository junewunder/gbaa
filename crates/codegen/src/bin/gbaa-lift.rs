//! `gbaa-lift ROM OUT [--name NAME] [--holes FILE] [--bars FILE]
//! [--names DIR]... [--no-data-names] [--layout guest|packed] [--fn-ids rom|dense] [--drop-standin KEY] [--plant AT]
//! [--fall-as-tail-call] [--irq-at-waits] [--ime-at-waits] [--takes-zeroed] [--gives-kept] [--patches-ignored] [--plant-slot=AT] [--plant-lent=AT] [--plant-div=AT] [--plant-aligned=KEY]
//! [--shadow-locals] [--keep-dead-writes] [--keep-temps] [--no-field-types] [--no-local-names] [--no-let-names] [--no-ref-binds] [--no-reg-split] [--no-prototype-shapes] [--plant-proto=KEY] [--no-for-loops] [--no-stack-params] [--helpers FILE] [--protos FILE] [--plant-protos=FILE] [--plant-helper] [--no-generated-helpers] [--copies N] [--holes-only [--flow]]
//! [--fn-check KEY]... [--fn-check-helper NAME]... [--replace FILE [--set NAME=VALUE]...] [--seed N] [--runs N] [--interp-every N]
//! [--plant-reference] [--fn-check-cuts] [--text-edit FILE] [--cut DIR [KEY]...]`,
//! or `gbaa-lift ROM --find FIELD [FLAGS]`:
//! the stage-A lifter (`codegen::native`; docs/native-port-design.md,
//! stage A). Writes the whole program as a Rust crate to OUT (`Cargo.toml`,
//! `src/`, a copy of the ROM for its data, `report.txt`, its repeated pure
//! regions, `clones.txt` (`codegen::native::clones`), and its metrics
//! as TOML, `metrics.toml`), with the
//! stand-ins and jump targets the holes file gives. Fails, naming each, if
//! a hard hole is left: the crate then has a `compile_error!` for each and
//! won't build.
//!
//! Set `GBAA_LIFT_TIMINGS` to log per-stage wall times to stderr.
//! `RAYON_NUM_THREADS` sets the worker count for parallel passes.
//!
//! RAM's globals (`codegen::native::globals`, unit `native/ram-globals`)
//! take their names from the names files in DIR whose `[map]` names this
//! ROM (default `$GBAA_DATA/names`, the mod view's maps, library ones
//! included, with the repo's `names/` layered over it, unit
//! `native/lift-names-default`; `--no-data-names` leaves out
//! `$GBAA_DATA/names`; none is fine; `--names` again layers
//! another DIR's over the ones before, as Kirby & the Amazing Mirror's
//! lift takes katam's map from `$GBAA_DATA/names` and the repo's hand
//! names over it, unit `native/mirror-katam-names`); so do the lifted
//! functions and the data whose address the code takes as a constant
//! (`codegen::native::named`, unit `native/lift-fn-names`; not with
//! `--copies`), which the report counts. Where the files give types
//! (`[types]`, prototypes, `[locals]`: a decomp's DWARF through
//! `pret-names`), an access through a pointer they type prints as its
//! named field (`g.get(Ref::<t::Kirby>::new(r4).hp())`;
//! `codegen::native::fields`, unit `native/lift-typed-access`), over the
//! same byte access; `--no-field-types` leaves that out. Where they give
//! `[locals]` or prototypes, a function's register locals and parameters
//! take their variables' names where liveness agrees, else a `// dwarf
//! r4: name` comment where the variable's range starts
//! (`codegen::native::local_names`, unit `native/lift-local-names`);
//! `--no-local-names` leaves that out. A value printed as its own `let`
//! takes a name from what it holds (a global's, a field's, its register's
//! variable's: `codegen::native::value_names`, unit
//! `native/lift-let-names`); `--no-let-names` leaves them `vN`. A pointer
//! variable is declared the `Ref<T>` its accesses make of it
//! (`codegen::native::ref_binds`, unit `native/lift-pointer-types`);
//! `--no-ref-binds` leaves it `u32`, each access making its `Ref`. A
//! register local reused for unrelated values is one local per web, each
//! named from DWARF where its own accesses have a name
//! (`codegen::native::reg_split`, unit `readable/register-split`);
//! `--no-reg-split` keeps each register one local. `--layout guest` (the
//! default) puts them at the guest's offsets, the native check's layout;
//! `--layout packed` makes them fields in the lifter's order, the rest of
//! RAM bytes, the play layout, which must draw the same frames (unit
//! `native/lift-packed-layout`).
//! `--fn-ids dense` (unit `native/fnref-dense`) makes each function whose
//! every address the function flow proved an ID from 1 (`DENSE`): its
//! words in the crate's copy of the ROM (`rom.gba`) and its constants in
//! the code are the ID; the rest keep their keys, as at `--fn-ids rom`
//! (the default, the native check's: RAM then holds the play build's
//! numbers). A dense build must draw the same frames (`route-check
//! --dense`).
//!
//! `--bars FILE` (`crates/codegen/lift-check.toml`, unit
//! `native/lift-bars`) holds the report's metrics to the maxima of
//! `[program.NAME.bars]`: the lift fails naming each metric over its bar,
//! with both numbers, after writing the crate. Metrics under their bars
//! are listed, to be lowered.
//!
//! The check's controls (`just lift-check`): `--drop-standin KEY` leaves
//! the holes file's stand-in for function KEY (hex) out, a planted hard
//! hole the lift must name; `--plant AT` makes the store of the
//! instruction at AT (hex) store its value plus one, a planted wrong store
//! the native check must catch; `--fall-as-tail-call` prints a fall or
//! jump into another function's entry as stage A first did, a tail call
//! with r4-r12 and the flags zeroed (after a call that returns into one
//! too), which the native check must catch on
//! `agb/native-fallthrough` (unit `native/lift-fallthrough`) and
//! `agb/native-entry-jump` (unit `native/entry-jump-test-program`);
//! `--irq-at-waits` runs an IRQ at a wait whatever the CPSR's I bit, as
//! stage A first did, where the hardware holds it until a critical
//! section's end, which the native check must catch on
//! `agb/native-irq-hold` (unit `native/lift-irq-hold`); `--ime-at-waits`
//! leaves an IRQ pending when a store sets `IME` again to the next wait,
//! as stage A first did, where the hardware takes it at once, which the
//! native check must catch on `agb/native-ime-release` (unit
//! `native/ime-release`); `--takes-zeroed` starts a function that takes
//! r4-r11 from its callers with them zeroed at every call that passes
//! them, as stage A first did, which the native check must catch on
//! `agb/native-takes` (unit `native/taker-test-program`); `--gives-kept`
//! leaves a caller's r4-r11 as they were after a call of a function that
//! gives them back, as stage A first did, which the native check must
//! catch on `agb/native-gives` (unit `native/lift-gives`);
//! `--patches-ignored` runs a RAM copy the code patches as its ROM bytes,
//! with no run to see the patches (`codegen::patches`), as stage A first
//! did, which the native check must catch on `agb/native-patched-loop`
//! (unit `native/lift-patched-iwram-loops`); `--plant-slot=AT`
//! makes the store of the instruction at AT, which must be to a stack slot
//! printed as a Rust local, store its value plus one, which the native
//! check must catch on `agb/native-frame-locals` (unit
//! `native/frame-locals`); `--plant-lent=AT` does the same to a store
//! through a borrowed parameter (a `Lent`, a pointer to a caller's stack
//! local), which it must catch on `c-chain-gcc` (unit
//! `native/lift-lent-print`); `--plant-div=AT` makes the call of libgcc's
//! division at AT (the call's last instruction: a Thumb `bl`'s second
//! half), which must print as `/` or `%`, give its value plus one,
//! which it must catch on `c-div` (unit `native/lift-libgcc-div`);
//! `--plant-aligned=KEY` takes the function at KEY to be passed r0-r3
//! word-aligned whatever its callers pass, so its loads through them drop
//! their rotates, which a guest-pc build's `ld32`/`ld16` must stop on
//! where one isn't, on `c-align` (unit `native/lift-aligned-params`);
//! `--plant-layout=AT`, with `--layout packed`, places the global at guest
//! address AT a word past its field, which `route-check --planted-packed`
//! must catch, on `c-hw`.
//!
//! Where the names files give a function's prototype, its parameters and
//! result are the prototype's, hole or not, unless its summary proves
//! the prototype wrong (`codegen::native::shape`, unit
//! `native/lift-signature-holes`; the report lists each refused);
//! `--no-prototype-shapes` prints the summaries' shapes alone.
//! `--plant-proto=KEY` takes function KEY's prototype to return nothing,
//! unchecked: a planted wrong prototype the native check must catch.
//! `--protos FILE` reads a protos file's `[[proto]] fn, proto, why`
//! (`codegen::native::protos`, unit `native/lift-proto-overrides`): each
//! a function's prototype over the names files', whose refusal by the
//! summaries is a hard hole naming the read (`just lift` passes
//! `protos/<name>.toml` or `mods/<name>/protos.toml`).
//! `--plant-protos=FILE` reads another, whose prototypes are taken
//! unchecked: a planted wrong override the native check must catch.
//!
//! `--shadow-locals` keeps every stack local in the frame's bytes as well
//! and prints a `shadow local:` line to stderr wherever a load from a
//! local differs from them: something the escape analysis didn't see
//! wrote the frame. A lent local is kept there too, and its `Lent`
//! carries its guest address, so a load through a borrowed parameter is
//! checked the same way: a write the lend analysis didn't see. A check by hand, not part of the lift check.
//!
//! `--keep-dead-writes` prints every write of a register or flag, as
//! stage A first did, also those nothing reads after them (unit
//! `native/lift-dead-writes`), which the lift leaves out: the report and
//! `dead_flag_writes` count the flag writes among them. A measure by
//! hand: they change nothing the native check sees.
//!
//! `--keep-temps` prints every IR value as its own `let`, as stage A
//! first did, constants included; the lift prints a pure value used once,
//! and a constant, inside its use (unit `native/lift-inline-temps`). The
//! report and `value_lets` count the `let`s. A measure by hand too.
//!
//! `--no-stack-params` keeps every callee's stack arguments in its
//! caller's frame's bytes, as before unit `readable/lift-stack-args`; the
//! lift passes a direct callee that only loads them each as a parameter
//! (`saN`, N its offset from the callee's entry sp).
//!
//! `--helpers FILE` reads the helpers declared by example in FILE's
//! `[[helper]]`s (`codegen::native::helpers`; native/lift-helper-match):
//! each prints once in `helpers.rs`, its body the region at its `like`
//! site, and every region alike it prints as its call; the report lists
//! the calls, the near misses and the matches left. A helper refused (its
//! name, its params, a region that isn't a function) is a hard hole. `just
//! lift` and lift-check pass `helpers/<name>.toml` (a game's
//! `mods/<name>/helpers.toml`) where there is one. `--plant-helper` makes
//! each body wrong, which the native check must catch. A `[[helper]]`'s
//! own `body` (an LLM's) prints in the region's place;
//! `--fn-check-helper NAME` (repeatable; native/fn-check-helper) checks
//! it in the per-function check's build: at each call, while its budget
//! lasts (`--seed`, `--runs`; 1 and 2000 unless given), the region
//! (`ref_h_NAME`) and the body run from the same state, then variants of
//! its inputs and the RAM bytes the region loaded, their values and ends
//! compared; `--plant-helper` there makes only the body wrong.
//!
//! Generated helpers (readable/lift-helper-auto): every pure region
//! repeated past the bar of `crates/codegen/lift-check.toml`'s
//! `[generated_helpers]` (`min_ops`, `min_sites`; read from the working
//! directory, the repo root) prints once as a helper named by its shape,
//! `h_<hash>`, and a call at every exact match, as a declared one does; a
//! `[[helper]]` of the same region names it instead.
//! `--no-generated-helpers` makes none.
//!
//! `--no-for-loops` prints every structured loop as a `loop`, as stage A
//! first did; the lift prints a counted loop as a `for` over its range: of
//! one block from a constant start (unit `native/lift-for-loops`), or of
//! any number of blocks to a bound the guard before it proves the range
//! of (unit `native/lift-for-bounds`), or tested at its start, which may
//! leave before the first round (unit `native/lift-for-top-tested`); the
//! bound may be loaded from RAM each round where nothing in a round stores
//! to it (unit `native/lift-for-ram-bounds`), or from a stack local, its
//! range shown by a guard in the block before the way in too (unit
//! `native/lift-for-ram-bounds-games`). The report counts both
//! (`loops_for`, `loops_not_for`). A measure by hand too. `GBAA_FOR_WHY=1`
//! prints to stderr why each loop of several blocks stays a `loop`, and
//! each one's range that doesn't, and (`for-why irq:`) what makes the IRQ
//! handlers store anywhere: the functions they reach whose own blocks may,
//! by block.
//!
//! `src/` is `main.rs` (the prelude, RAM, `ENTRY`), `fns.rs` (`FNS`) and
//! the functions in modules of about 4,000 lines (`codegen::native::modules`,
//! unit `native/lift-modules`), so rustc builds them in parallel: one per
//! source file the names files give (`script_pokemon_util.rs`; unit
//! `native/lift-modules-by-source`), the rest by address; a `.rs`
//! file there from an earlier lift that this one didn't write is removed.
//! `--copies N` writes the modules N times over under different names: a
//! synthetic large lift, for measuring the build of a game-sized crate.
//!
//! `--fn-check KEY` (repeatable; unit `native/fn-check-any`, `just
//! fn-check`) writes the per-function check's build: function KEY's
//! replacement (its stand-in, from the holes file or `--replace FILE`'s
//! `[[standin]]`s, which go over the holes file's; with none, the lift
//! itself, which `--plant` makes a planted wrong one) against its lift,
//! both in the crate, the program run headless under the check's driver
//! (`codegen::native::FN_CHECK_DRIVER`). Its seed and budget are the
//! stand-in's `check = { seed, runs, digest }`, or 1 and 2000 runs;
//! `--seed` and `--runs` override them (and drop the recorded digest).
//! The interpreter is a second reference (unit `native/fn-check-interp`):
//! every Nth compared run (`--interp-every N`, 8 unless given; 0 never;
//! never at `--layout packed`, whose RAM isn't the guest's bytes) it runs
//! the ROM's code from the same state, untimed, and its end must be the
//! lift's. `--plant-reference` puts `--plant`'s store in the reference
//! too, a planted wrong lift that only the interpreter can catch.
//! A mod's cut (`--replace DIR/replace.toml`) checked is the replacement,
//! its lifted signature behind an adapter (unit `native/lift-mod-run`);
//! `--fn-check-cuts` checks every cut the replace file has.
//!
//! The game's text (unit `native/lift-text-editable`, where the names
//! files have a text table): each string the code's constants lead to is
//! a static in `src/text.rs` (`codegen::native::text_statics`), its text a
//! literal the build encodes into the ROM, so an edit of it shows on
//! screen. `--text-edit FILE` (TOML, `TEXT_0840ABCD = "…"` by static name)
//! prints those literals in place of the decoded ones: an editor's edit,
//! made by the lifter, for a mod's check.
//!
//! `--cut DIR [KEY]...` (unit `native/lift-mod-cut`;
//! `codegen::native::cut`) cuts functions KEY (hex keys, or names as the
//! names files give them, a renamed one's earlier name too:
//! `codegen::names::SourceMap::resolve`) into a mod at DIR: each one's whole printed
//! text, names and all, to `DIR/src/<name>.rs` to edit and `DIR/orig/`
//! as cut, and `DIR/replace.toml`, a holes file whose `[[cut]]`s
//! `--replace DIR/replace.toml` builds the lift with (each cut in its
//! function's place; a cut keeps the lifted signature, so a holes file's
//! stand-in can't be cut; a checked one is the check's replacement). With no KEY it re-cuts
//! the mod's functions. A re-cut of an edited file three-way merges the
//! new print into it (`git merge-file`), and fails on a conflict. The
//! crate is written as usual. A lift with `--replace` of a cut whose
//! `orig/` isn't what it prints says so: re-cut to merge.
//! `--set NAME=VALUE` (with `--replace`; unit `native/lift-mod-run-ab`)
//! sets each `const NAME` in the cuts to VALUE for this lift, the files
//! untouched: a mod's switch flipped (`just lift-mod-run --set`). A NAME
//! no cut has fails.
//!
//! `--find FIELD` (unit `native/lift-find-field`; `just lift-find`;
//! `codegen::native::find_field`) lifts and writes nothing (no OUT): it
//! lists the functions whose loads and stores the lift places on FIELD,
//! a field of a struct the names files type or a datum by name (any
//! layer's), writers
//! then readers, by source line and path, then those whose address is
//! one of several, the field's among them. Fails when nothing names it.
//! A busy field outruns it: Amazing Mirror's `xspeed` listed 1,139
//! writers. `--route ROUTE [--frames [A-]B]` (unit
//! `native/lift-find-on-route`; `codegen::native::find_route`) lists
//! only those that stored to it while ROUTE's presses played in the
//! interpreter from frame A through B (the route's end without
//! `--frames`), by place, with their lines, frames, the values written
//! and the function `lr` was in; it builds the functions and prints
//! none, so it takes the interpreter's time more than the lift's. Fails
//! when no store hit it.
//!
//! `--holes-only` finds the hard holes and writes nothing (OUT is
//! ignored): no function-address flow, heap pointers or modules
//! (`codegen::native::Holes::holes_only`, the hole report's lift), so not
//! the summary holes that rest on the flow's callee sets; `--flow` follows
//! the function addresses too, for the whole lift's holes exactly. Prints
//! the count of each kind and each hole, and exits 0 whatever it found.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// As it was compiled in, links and all: the factory builds a lane's tree
/// by a path that outlasts the tree's own.
fn crates_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("crates/")
        .to_path_buf()
}

fn main() -> ExitCode {
    codegen::init_workers();
    analysis::cap::require_cap("gbaa-lift");
    let args: Vec<String> = std::env::args().skip(1).collect();
    let usage = || {
        eprintln!(
            "usage: gbaa-lift ROM OUT [--name NAME] [--holes FILE] [--bars FILE] [--names DIR]... [--no-data-names] [--layout guest|packed] [--fn-ids rom|dense] [--drop-standin KEY] [--plant AT] [--fall-as-tail-call] [--irq-at-waits] [--ime-at-waits] [--takes-zeroed] [--gives-kept] [--plant-slot=AT] [--plant-lent=AT] [--plant-div=AT] [--plant-aligned=KEY] [--plant-layout=AT] [--shadow-locals] [--keep-dead-writes] [--keep-temps] [--no-field-types] [--no-local-names] [--no-let-names] [--no-ref-binds] [--no-reg-split] [--no-prototype-shapes] [--plant-proto=KEY] [--no-for-loops] [--no-stack-params] [--helpers FILE] [--protos FILE] [--plant-protos=FILE] [--plant-helper] [--no-generated-helpers] [--copies N] [--holes-only [--flow]] [--fn-check KEY]... [--fn-check-helper NAME]... [--replace FILE [--set NAME=VALUE]...] [--seed N] [--runs N] [--interp-every N] [--plant-reference] [--fn-check-cuts] [--text-edit FILE] [--cut DIR [KEY]...] | gbaa-lift ROM --find FIELD [--route ROUTE [--frames [A-]B]] [FLAGS]"
        );
        ExitCode::FAILURE
    };
    // `gbaa-lift ROM --find FIELD` needs no OUT.
    let finding = args.get(1).is_some_and(|a| a == "--find");
    let (rom, out, rest) = match &args[..] {
        [rom, rest @ ..] if finding => (rom, "", rest),
        [rom, out, rest @ ..] => (rom, out.as_str(), rest),
        _ => return usage(),
    };
    let (mut name, mut holes, mut bars) = (None, None, None);
    let mut names: Vec<PathBuf> = Vec::new();
    let (mut drop, mut plant, mut tail, mut irq_at_waits) = (None, None, false, false);
    let (mut ime_at_waits, mut takes_zeroed, mut keep_dead) = (false, false, false);
    let mut gives_kept = false;
    let mut patches_ignored = false;
    let mut keep_temps = false;
    let mut no_field_types = false;
    let mut no_local_names = false;
    let mut no_data_names = false;
    let mut no_for_loops = false;
    let mut no_stack_params = false;
    let (mut helpers_file, mut plant_helper): (Option<PathBuf>, bool) = (None, false);
    let (mut protos_file, mut plant_protos): (Option<PathBuf>, Option<PathBuf>) = (None, None);
    let mut no_generated_helpers = false;
    let mut no_let_names = false;
    let mut no_ref_binds = false;
    let mut no_reg_split = false;
    let (mut no_proto_shapes, mut plant_proto) = (false, None);
    let (mut holes_only, mut holes_flow) = (false, false);
    let (mut plant_slot, mut shadow, mut copies) = (None, false, 1);
    let mut plant_lent = None;
    let mut plant_div = None;
    let mut plant_layout = None;
    let mut plant_aligned = None;
    let (mut fn_check, mut replace, mut seed, mut runs) = (Vec::new(), None, None, None);
    let mut fn_check_helpers: Vec<String> = Vec::new();
    let (mut interp_every, mut plant_reference) = (8, false);
    let mut fn_check_cuts = false;
    let mut sets: Vec<(String, String)> = Vec::new();
    let mut layout = codegen::native::globals::Layout::Guest;
    let mut fn_ids_dense = false;
    let mut text_edit = None;
    let (mut cut_dir, mut cut_keys): (Option<PathBuf>, Vec<String>) = (None, Vec::new());
    let mut find: Option<String> = None;
    let (mut find_route, mut find_frames): (Option<PathBuf>, Option<(u64, u64)>) = (None, None);
    let hex = |s: &str| u32::from_str_radix(s.trim_start_matches("0x"), 16).ok();
    let mut it = rest.iter().peekable();
    while let Some(a) = it.next() {
        if a == "--fall-as-tail-call" {
            tail = true;
            continue;
        }
        if a == "--irq-at-waits" {
            irq_at_waits = true;
            continue;
        }
        if a == "--ime-at-waits" {
            ime_at_waits = true;
            continue;
        }
        if a == "--takes-zeroed" {
            takes_zeroed = true;
            continue;
        }
        if a == "--patches-ignored" {
            patches_ignored = true;
            continue;
        }
        if a == "--gives-kept" {
            gives_kept = true;
            continue;
        }
        if a == "--keep-dead-writes" {
            keep_dead = true;
            continue;
        }
        if a == "--keep-temps" {
            keep_temps = true;
            continue;
        }
        if a == "--no-field-types" {
            no_field_types = true;
            continue;
        }
        if a == "--no-data-names" {
            no_data_names = true;
            continue;
        }
        if a == "--no-local-names" {
            no_local_names = true;
            continue;
        }
        if a == "--no-reg-split" {
            no_reg_split = true;
            continue;
        }
        if a == "--no-ref-binds" {
            no_ref_binds = true;
            continue;
        }
        if a == "--no-let-names" {
            no_let_names = true;
            continue;
        }
        if a == "--no-prototype-shapes" {
            no_proto_shapes = true;
            continue;
        }
        if a == "--plant-helper" {
            plant_helper = true;
            continue;
        }
        if a == "--no-generated-helpers" {
            no_generated_helpers = true;
            continue;
        }
        if a == "--no-stack-params" {
            no_stack_params = true;
            continue;
        }
        if a == "--no-for-loops" {
            no_for_loops = true;
            continue;
        }
        if a == "--holes-only" {
            holes_only = true;
            continue;
        }
        if a == "--flow" {
            holes_flow = true;
            continue;
        }
        if a == "--plant-reference" {
            plant_reference = true;
            continue;
        }
        if a == "--fn-check-cuts" {
            fn_check_cuts = true;
            continue;
        }
        if a == "--shadow-locals" {
            shadow = true;
            continue;
        }
        if a == "--cut" {
            let Some(d) = it.next() else {
                return usage();
            };
            cut_dir = Some(PathBuf::from(d));
            while let Some(k) = it.next_if(|k| !k.starts_with("--")) {
                cut_keys.push(k.clone());
            }
            continue;
        }
        // One word, so the lift check's `planted_flags` can name it.
        if let Some(f) = a.strip_prefix("--plant-protos=") {
            plant_protos = Some(PathBuf::from(f));
            continue;
        }
        if let Some(k) = a.strip_prefix("--plant-proto=") {
            match hex(k) {
                Some(k) => plant_proto = Some(k),
                None => return usage(),
            }
            continue;
        }
        if let Some(k) = a.strip_prefix("--plant-aligned=") {
            match hex(k) {
                Some(k) => plant_aligned = Some(k),
                None => return usage(),
            }
            continue;
        }
        if let Some(at) = a.strip_prefix("--plant-div=") {
            match hex(at) {
                Some(at) => plant_div = Some(at),
                None => return usage(),
            }
            continue;
        }
        if let Some(at) = a.strip_prefix("--plant-layout=") {
            match hex(at) {
                Some(at) => plant_layout = Some(at),
                None => return usage(),
            }
            continue;
        }
        if let Some(at) = a.strip_prefix("--plant-lent=") {
            match hex(at) {
                Some(at) => plant_lent = Some(at),
                None => return usage(),
            }
            continue;
        }
        if let Some(at) = a.strip_prefix("--plant-slot=") {
            match hex(at) {
                Some(at) => plant_slot = Some(at),
                None => return usage(),
            }
            continue;
        }
        match (a.as_str(), it.next()) {
            ("--name", Some(n)) => name = Some(n.clone()),
            ("--holes", Some(f)) => holes = Some(PathBuf::from(f)),
            ("--helpers", Some(f)) => helpers_file = Some(PathBuf::from(f)),
            ("--protos", Some(f)) => protos_file = Some(PathBuf::from(f)),
            ("--bars", Some(f)) => bars = Some(PathBuf::from(f)),
            ("--names", Some(d)) => names.push(PathBuf::from(d)),
            ("--layout", Some(l)) if l == "guest" => {
                layout = codegen::native::globals::Layout::Guest
            }
            ("--layout", Some(l)) if l == "packed" => {
                layout = codegen::native::globals::Layout::Packed
            }
            ("--fn-ids", Some(l)) if l == "rom" || l == "dense" => fn_ids_dense = l == "dense",
            ("--drop-standin", Some(k)) if hex(k).is_some() => drop = hex(k),
            ("--plant", Some(a)) if hex(a).is_some() => plant = hex(a),
            ("--fn-check", Some(k)) if hex(k).is_some() => fn_check.push(hex(k).unwrap()),
            ("--fn-check-helper", Some(n)) => fn_check_helpers.push(n.clone()),
            ("--replace", Some(f)) => replace = Some(PathBuf::from(f)),
            ("--set", Some(nv))
                if nv
                    .split_once('=')
                    .is_some_and(|(n, v)| !n.is_empty() && !v.is_empty()) =>
            {
                let (n, v) = nv.split_once('=').unwrap();
                sets.push((n.to_string(), v.to_string()));
            }
            ("--find", Some(f)) => find = Some(f.clone()),
            ("--route", Some(f)) => find_route = Some(PathBuf::from(f)),
            ("--frames", Some(f)) if frame_span(f).is_some() => find_frames = frame_span(f),
            ("--text-edit", Some(f)) => text_edit = Some(PathBuf::from(f)),
            ("--seed", Some(n)) if n.parse::<u64>().is_ok() => seed = n.parse().ok(),
            ("--runs", Some(n)) if n.parse::<u32>().is_ok_and(|n| n > 0) => runs = n.parse().ok(),
            ("--interp-every", Some(n)) if n.parse::<u32>().is_ok() => {
                interp_every = n.parse().unwrap()
            }
            ("--copies", Some(n)) if n.parse::<usize>().is_ok_and(|n| n >= 1) => {
                copies = n.parse().unwrap()
            }
            _ => return usage(),
        }
    }
    if find_route.is_some() && find.is_none() || find_frames.is_some() && find_route.is_none() {
        eprintln!("gbaa-lift: --route goes with --find, --frames with --route");
        return usage();
    }
    let started = std::time::Instant::now();
    let bytes = match std::fs::read(rom) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("gbaa-lift: {rom}: {e}");
            return ExitCode::FAILURE;
        }
    };
    let name = name.unwrap_or_else(|| {
        Path::new(rom)
            .file_stem()
            .map(|s| s.to_string_lossy().to_lowercase())
            .unwrap_or_default()
    });
    let mut holes = match &holes {
        Some(p) => match std::fs::read_to_string(p)
            .map_err(|e| e.to_string())
            .and_then(|t| codegen::native::Holes::parse(&t))
        {
            Ok(h) => h,
            Err(e) => {
                eprintln!("gbaa-lift: {}: {e}", p.display());
                return ExitCode::FAILURE;
            }
        },
        None => codegen::native::Holes::default(),
    };
    // The per-function check's replacements (`--replace FILE`): its
    // stand-ins, over the holes file's; and a mod's cuts.
    let mut cut_origs = std::collections::BTreeMap::new();
    if let Some(p) = &replace {
        match std::fs::read_to_string(p)
            .map_err(|e| e.to_string())
            .and_then(|t| codegen::native::Holes::parse(&t))
        {
            Ok(r) => {
                holes.standins.extend(r.standins);
                holes.checks.extend(r.checks);
                holes.lr.extend(r.lr);
                holes.standin_protos.extend(r.standin_protos);
                let sha = codegen::names::sha1_hex(&bytes);
                if let Some(c) = r.cut_rom.filter(|c| !c.eq_ignore_ascii_case(&sha)) {
                    eprintln!(
                        "gbaa-lift: {}: cut from ROM {c}, not this one ({sha})",
                        p.display()
                    );
                    return ExitCode::FAILURE;
                }
                if fn_check_cuts {
                    fn_check.extend(r.cut_files.keys().copied());
                }
                match codegen::native::cut::read_files(p, &r.cut_files) {
                    Ok((mut cuts, origs)) => {
                        // `--set NAME=VALUE`: each a const in the cuts, set.
                        for (n, v) in &sets {
                            let mut hits = 0;
                            for t in cuts.values_mut() {
                                let (u, k) = codegen::native::cut::set_const(t, n, v);
                                *t = u;
                                hits += k;
                            }
                            if hits == 0 {
                                eprintln!(
                                    "gbaa-lift: --set {n}={v}: no cut of {} has a const {n}",
                                    p.display()
                                );
                                return ExitCode::FAILURE;
                            }
                        }
                        holes.cuts.extend(cuts);
                        cut_origs = origs;
                    }
                    Err(e) => {
                        eprintln!("gbaa-lift: {e}");
                        return ExitCode::FAILURE;
                    }
                }
            }
            Err(e) => {
                eprintln!("gbaa-lift: {}: {e}", p.display());
                return ExitCode::FAILURE;
            }
        }
    }
    if replace.is_none() && !sets.is_empty() {
        eprintln!("gbaa-lift: --set sets a const in a mod's cuts: it needs --replace");
        return ExitCode::FAILURE;
    }
    for k in fn_check {
        let mut c = holes.checks.get(&k).copied().unwrap_or_default();
        if seed.is_some() || runs.is_some() {
            // Another seed or budget: the recorded digest isn't theirs.
            c.digest = None;
        }
        c.seed = seed.unwrap_or(c.seed);
        c.runs = runs.unwrap_or(c.runs);
        holes.fn_check.insert(k, c);
    }
    if let Some(k) = drop
        && holes.standins.remove(&k).is_none()
    {
        eprintln!("gbaa-lift: --drop-standin {k:#010x}: the holes file has no stand-in for it");
        return ExitCode::FAILURE;
    }
    if let Some(p) = &helpers_file {
        match std::fs::read_to_string(p)
            .map_err(|e| e.to_string())
            .and_then(|t| codegen::native::helpers::parse(&t))
        {
            Ok(h) => holes.helpers = h,
            Err(e) => {
                eprintln!("gbaa-lift: {}: {e}", p.display());
                return ExitCode::FAILURE;
            }
        }
    }
    holes.plant_helper = plant_helper;
    for n in fn_check_helpers {
        let c = codegen::native::FnCheck {
            seed: seed.unwrap_or(1),
            runs: runs.unwrap_or(2000),
            digest: None,
        };
        holes.fn_check_helpers.insert(n, c);
    }
    // The generated helpers' bar (readable/lift-helper-auto), from the
    // lift check's file: a lift outside the repo makes none.
    let bar_file = Path::new(codegen::native::lift_check::FILE);
    if !no_generated_helpers && bar_file.exists() {
        match std::fs::read_to_string(bar_file)
            .map_err(|e| e.to_string())
            .and_then(|t| codegen::native::helpers::Bar::parse(&t))
        {
            Ok(b) => holes.generated_helpers = b,
            Err(e) => {
                eprintln!("gbaa-lift: {}: {e}", bar_file.display());
                return ExitCode::FAILURE;
            }
        }
    }
    holes.plant = plant;
    holes.plant_reference = plant_reference;
    // A packed layout's RAM isn't the guest's bytes, nor is a dense
    // build's (its function pointers are IDs): no interpreter.
    holes.fn_check_interp = match layout {
        codegen::native::globals::Layout::Guest if !fn_ids_dense => interp_every,
        _ => 0,
    };
    holes.fn_ids_dense = fn_ids_dense;
    holes.fall_as_tail_call = tail;
    holes.irq_at_waits = irq_at_waits;
    holes.ime_at_waits = ime_at_waits;
    holes.takes_zeroed = takes_zeroed;
    holes.patches_ignored = patches_ignored;
    holes.gives_kept = gives_kept;
    holes.keep_dead_writes = keep_dead;
    holes.keep_temps = keep_temps;
    holes.no_for_loops = no_for_loops;
    holes.no_stack_params = no_stack_params;
    holes.no_let_names = no_let_names;
    holes.no_ref_binds = no_ref_binds;
    holes.no_reg_split = no_reg_split;
    holes.plant_slot = plant_slot;
    holes.plant_lent = plant_lent;
    holes.plant_div = plant_div;
    holes.plant_layout = plant_layout;
    holes.plant_aligned = plant_aligned;
    holes.shadow_locals = shadow;
    holes.copies = copies;
    holes.layout = layout;
    if let Some(p) = &text_edit {
        let t = std::fs::read_to_string(p)
            .map_err(|e| format!("{e}"))
            .and_then(|t| t.parse::<toml::Table>().map_err(|e| format!("{e}")));
        let t = match t {
            Ok(t) => t,
            Err(e) => {
                eprintln!("gbaa-lift: --text-edit {}: {e}", p.display());
                return ExitCode::FAILURE;
            }
        };
        for (k, v) in t {
            let Some(v) = v.as_str() else {
                eprintln!("gbaa-lift: --text-edit {}: {k}: not a string", p.display());
                return ExitCode::FAILURE;
            };
            holes.text_edits.insert(k, v.to_string());
        }
    }
    if holes_flow && !holes_only {
        return usage();
    }
    holes.holes_only = holes_only;
    holes.find_touches = find.is_some();
    holes.spans_only = find_route.is_some();
    holes.holes_flow = holes_flow;
    // By default the mod view's maps (`$GBAA_DATA/names`, which apply only
    // by the ROM's sha1), with the repo's hand names over them.
    if names.is_empty() {
        if !no_data_names {
            names.extend(data_dir().map(|d| d.join("names")));
        }
        names.push(crates_dir().parent().expect("the repo").join("names"));
    }
    let sha = codegen::names::sha1_hex(&bytes);
    let files = names.iter().try_fold(Vec::new(), |mut all, d| {
        all.extend(
            codegen::names::files_for(d, &sha).map_err(|e| format!("{}: {e}", d.display()))?,
        );
        Ok::<_, String>(all)
    });
    // The map, for `--cut` and `--find` to take a name any layer gave.
    let src_map;
    // A protos file's prototypes (native/lift-proto-overrides): read as
    // the names files', over theirs.
    // `--plant-protos=FILE`'s are taken unchecked: a planted wrong one
    // the native check must catch.
    let mut overrides = Vec::new();
    for (p, planted) in [(&protos_file, false), (&plant_protos, true)] {
        let Some(p) = p else { continue };
        match std::fs::read_to_string(p)
            .map_err(|e| e.to_string())
            .and_then(|t| codegen::native::protos::parse(&t))
        {
            Ok(o) => overrides.extend(o.into_iter().map(|o| (o, planted, p.clone()))),
            Err(e) => {
                eprintln!("gbaa-lift: {}: {e}", p.display());
                return ExitCode::FAILURE;
            }
        }
    }
    match files.and_then(|fs| codegen::names::SourceMap::load(&sha, &fs)) {
        Ok(mut map) => {
            for (o, planted, file) in &overrides {
                let k = match &o.func {
                    codegen::native::protos::FnRef::Key(k) => *k,
                    codegen::native::protos::FnRef::Name(n) => match map.resolve(n) {
                        Some((codegen::names::Kind::Func, k)) => k,
                        _ => {
                            eprintln!(
                                "gbaa-lift: {}: {n}: no names file names a function so",
                                file.display()
                            );
                            return ExitCode::FAILURE;
                        }
                    },
                };
                let name = codegen::saves::proto_name(&o.proto).expect("parse checked it");
                let item = map
                    .functions
                    .entry(k)
                    .or_insert_with(|| codegen::names::Item {
                        name: name.to_string(),
                        ..Default::default()
                    });
                item.proto = Some(o.proto.clone());
                item.forms.clear();
                holes.proto_overrides.insert(k, o.why.clone());
                if *planted {
                    holes.plant_protos.insert(k);
                }
                let name = map.functions[&k].name.clone();
                if codegen::saves::proto_regs(&map, &o.proto, &name).is_none() {
                    eprintln!(
                        "gbaa-lift: {}: {}: can't read its parameters' sizes (a struct the names files don't give, or a name that isn't the function's: {name})",
                        file.display(),
                        o.proto
                    );
                    return ExitCode::FAILURE;
                }
            }
            holes.names = map.data_sizes();
            holes.fn_srcs = map
                .functions
                .iter()
                .filter_map(|(&k, f)| Some((k, f.src.clone()?)))
                .collect();
            holes.fn_names = map
                .functions
                .keys()
                .filter_map(|&k| {
                    let id = map.ident(codegen::names::Kind::Func, k)?;
                    Some((k, id.to_string()))
                })
                .collect();
            // The files' types, if they give any: the report counts the
            // constant accesses that land on typed globals' fields, and
            // accesses through a typed pointer print as named fields.
            if !map.typed.is_empty() {
                holes.types = Some(std::sync::Arc::new(map.typed.clone()));
            }
            // Named values a field or global takes: stores and compares
            // of one print its name (native/lift-value-names).
            if map.typed.has_values() {
                holes.values = Some(std::sync::Arc::new(map.typed.clone()));
            }
            // Index analysis also serves ROM arrays in maps with no structs.
            let tables = map
                .typed
                .scalar_arrays
                .range(0x0800_0000..0x0d00_0000)
                .next()
                .is_some();
            if (!map.types.is_empty() || tables) && !no_field_types {
                holes.fields = Some(std::sync::Arc::new(codegen::native::fields::Maps {
                    types: map.typed.clone(),
                    locals: map.locals.clone(),
                }));
            }
            // Prototypes: each function's shape where the summaries don't
            // prove it wrong (native/lift-signature-holes).
            if !no_proto_shapes {
                holes.protos = map
                    .functions
                    .iter()
                    .filter_map(|(&k, item)| {
                        let (params, results) =
                            codegen::saves::proto_regs(&map, item.proto.as_deref()?, &item.name)?;
                        Some((k, (params, results as u8 & 0xf)))
                    })
                    .collect();
                // A prototype's other forms (pret's two-parameter
                // GetMonData2 beside GetMonData3): what every form
                // passes, where one passes fewer (readable/lift-proto-two-forms).
                holes.proto_forms = map
                    .functions
                    .iter()
                    .filter_map(|(&k, item)| {
                        let params = |p: &str| {
                            let name = codegen::saves::proto_name(p)?;
                            Some(codegen::saves::proto_regs(&map, p, name)?.0)
                        };
                        let all = item
                            .proto
                            .iter()
                            .chain(&item.forms)
                            .filter_map(|p| params(p));
                        let (every, any) = all.fold((0xf, 0), |(e, a), p| (e & p, a | p));
                        (!item.forms.is_empty() && every != any).then_some((k, every))
                    })
                    .collect();
            }
            if let Some(k) = plant_proto {
                match holes.protos.get(&k) {
                    Some(&(_, r)) if r != 0 => holes.plant_proto = Some(k),
                    _ => {
                        eprintln!(
                            "gbaa-lift: --plant-proto: 0x{k:08x} has no prototype returning a value"
                        );
                        return ExitCode::FAILURE;
                    }
                }
            }
            // A line table: each source line's first instruction gets its
            // `// file:line` comment.
            holes.lines = codegen::native::line_starts(&map);
            // DWARF variables or prototypes: register locals and
            // parameters take their names where liveness agrees.
            let dwarf = !no_local_names && (!map.locals.is_empty() || map.typed.has_protos());
            let text = map.text.is_some();
            let map = std::sync::Arc::new(map);
            src_map = Some(map.clone());
            if dwarf {
                holes.dwarf = Some(map.clone());
            }
            // A text table: constants pointing at text get its comment.
            if text {
                holes.text = Some(map);
            }
        }
        Err(e) => {
            eprintln!("gbaa-lift: names: {e}");
            return ExitCode::FAILURE;
        }
    }
    // The functions to cut: KEY by key or name, else the mod's own.
    let cut_mod = match cut_dir.as_deref().map(codegen::native::cut::CutMod::load) {
        Some(Err(e)) => {
            eprintln!("gbaa-lift: --cut: {e}");
            return ExitCode::FAILURE;
        }
        Some(Ok(m)) => m,
        None => None,
    };
    if cut_dir.is_some() {
        if cut_keys.is_empty() {
            holes.cut_want = cut_mod
                .iter()
                .flat_map(|m| m.funcs.keys().copied())
                .collect();
            if holes.cut_want.is_empty() {
                eprintln!("gbaa-lift: --cut: no KEY, and no cut there to re-cut");
                return ExitCode::FAILURE;
            }
        }
        for k in &cut_keys {
            // An identifier, or another name of one function's (an
            // earlier layer's, the decomp's: native/names-keep-source-lines).
            let by_name = src_map
                .as_ref()
                .and_then(|m| m.resolve(k))
                .filter(|&(kind, _)| kind == codegen::names::Kind::Func)
                .map(|(_, key)| key);
            let key = by_name
                .or_else(|| {
                    cut_mod
                        .as_ref()?
                        .funcs
                        .iter()
                        .find(|(_, n)| *n == k)
                        .map(|(&key, _)| key)
                })
                .or_else(|| hex(k.strip_prefix("f_").unwrap_or(k)));
            match key {
                Some(key) => {
                    holes.cut_want.insert(key);
                }
                None => {
                    eprintln!("gbaa-lift: --cut: {k}: names no function (a hex key or a name)");
                    return ExitCode::FAILURE;
                }
            }
        }
    }
    // Read before the lift, so a bad file fails at once.
    let bars = match &bars {
        Some(p) => match std::fs::read_to_string(p)
            .map_err(|e| e.to_string())
            .and_then(|t| codegen::native::metrics::bars(&t, &name))
        {
            Ok(b) => Some((p, b)),
            Err(e) => {
                eprintln!("gbaa-lift: {}: {e}", p.display());
                return ExitCode::FAILURE;
            }
        },
        None => None,
    };
    let timings = std::env::var_os("GBAA_LIFT_TIMINGS").is_some();
    if timings {
        eprintln!(
            "gbaa-lift: read inputs {:.3}s",
            started.elapsed().as_secs_f64()
        );
    }
    let lifted = codegen::native::lift(&bytes, &name, &holes);
    if timings {
        eprintln!(
            "gbaa-lift: through lift {:.3}s",
            started.elapsed().as_secs_f64()
        );
    }
    if let Some(field) = &find {
        use codegen::native::find_field;
        // A datum's other name (an earlier layer's, the decomp's) finds
        // it by its identifier.
        let field = &src_map
            .as_ref()
            .filter(|m| m.key_of(field).is_none())
            .and_then(|m| match m.resolve(field)? {
                (codegen::names::Kind::Data, a) => Some(m.ident(codegen::names::Kind::Data, a)?),
                _ => None,
            })
            .map_or_else(|| field.clone(), str::to_string);
        let names = find_field::Names {
            data: &holes.names,
            types: holes.types.as_deref(),
            lines: &holes.lines,
            fns: &holes.fn_names,
        };
        if !find_field::known(field, &names) {
            eprintln!(
                "gbaa-lift: --find {field}: no names file has a field or datum of that name for this ROM"
            );
            return ExitCode::FAILURE;
        }
        if let Some(route) = &find_route {
            return find_on_route(&bytes, field, route, find_frames, &names, &lifted.spans);
        }
        let hits = find_field::find(&lifted.touches, field, &names);
        print!("{}", find_field::report(field, &hits));
        return if hits.is_empty() {
            ExitCode::FAILURE
        } else {
            ExitCode::SUCCESS
        };
    }
    if holes_only {
        print!("{}", lifted.report);
        let n = codegen::native::holes_by_kind(&lifted.holes);
        for (k, n) in codegen::native::HoleKind::ALL.iter().zip(n) {
            println!("  {}: {n}", k.name());
        }
        for h in &lifted.holes {
            println!("  {h}");
        }
        return ExitCode::SUCCESS;
    }
    let out = Path::new(out);
    let crates = crates_dir();
    let cargo = format!(
        "# Generated by gbaa-lift. Don't edit; rerun `just lift`.\n\
         [package]\nname = \"gbaa-native-{name}\"\nversion = \"0.1.0\"\nedition = \"2024\"\npublish = false\n\n\
         # Its own workspace: not a member of gbaa's.\n[workspace]\n\n\
         [[bin]]\nname = \"gbaa-native-{name}\"\npath = \"src/main.rs\"\n\n\
         [dependencies]\n\
         armv4t = {{ path = \"{c}/armv4t\" }}\n\
         runtime = {{ path = \"{c}/runtime\" }}\n\
         native-host = {{ path = \"{c}/native-host\" }}\n\
         # The prelude's task coroutines (task_resume).\n\
         corosensei = \"0.3.4\"\n\n\
         # Each block's guest pc kept for a stop to name (the prelude's `pc`,\n\
         # put back from pcs.txt by build.rs): `just lift` and the checks\n\
         # build with it, a plain build without.\n\
         [features]\nguest-pc = []\n\n\
         [profile.release]\ndebug = false\nincremental = false\n",
        c = crates.display()
    );
    let write = |p: &Path, b: &[u8]| -> std::io::Result<()> {
        if let Some(d) = p.parent() {
            std::fs::create_dir_all(d)?;
        }
        // Unchanged files keep their times, so cargo doesn't rebuild.
        if std::fs::read(p).is_ok_and(|old| old == b) {
            return Ok(());
        }
        std::fs::write(p, b)
    };
    let src = out.join("src");
    let stale = |src: &Path| -> std::io::Result<()> {
        let Ok(dir) = std::fs::read_dir(src) else {
            return Ok(());
        };
        for e in dir {
            let p = e?.path();
            let mine = p
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.ends_with(".rs") && !lifted.files.iter().any(|(f, _)| f == n));
            if mine {
                std::fs::remove_file(&p)?;
            }
        }
        Ok(())
    };
    let r = write(&out.join("Cargo.toml"), cargo.as_bytes())
        // Each block's `pc`, out of src/ and back in a `guest-pc` build's copy.
        .and_then(|_| {
            write(
                &out.join("build.rs"),
                codegen::native::pc_marks::BUILD_RS.as_bytes(),
            )
        })
        .and_then(|_| {
            write(
                &out.join(codegen::native::pc_marks::TABLE),
                lifted.pc_table.as_bytes(),
            )
        })
        .and_then(|_| {
            lifted
                .files
                .iter()
                .try_for_each(|(f, t)| write(&src.join(f), t.as_bytes()))
        })
        .and_then(|_| stale(&src))
        .and_then(|_| {
            write(
                &out.join("rom.gba"),
                &dense_rom(&bytes, &lifted.dense_words),
            )
        })
        .and_then(|_| write(&out.join("report.txt"), lifted.report.as_bytes()))
        .and_then(|_| write(&out.join("clones.txt"), lifted.clones.as_bytes()))
        .and_then(|_| {
            write(
                &out.join("metrics.toml"),
                lifted.metrics.to_toml().as_bytes(),
            )
        });
    if timings {
        eprintln!(
            "gbaa-lift: through write {:.3}s",
            started.elapsed().as_secs_f64()
        );
    }
    if let Err(e) = r {
        eprintln!("gbaa-lift: {}: {e}", out.display());
        return ExitCode::FAILURE;
    }
    print!("{}", lifted.report);
    let mut ok = true;
    for k in codegen::native::cut::stale(&cut_origs, &lifted.cut_texts) {
        println!(
            "gbaa-lift: the cut of {} isn't what this lift prints: --cut its directory again to merge",
            codegen::native::cut::name_of(&lifted.cut_texts[&k], k)
        );
    }
    if let Some(dir) = &cut_dir {
        let texts: std::collections::BTreeMap<u32, String> = lifted
            .cut_texts
            .iter()
            .filter(|(k, _)| holes.cut_want.contains(k))
            .map(|(&k, t)| (k, t.clone()))
            .collect();
        let commit = std::process::Command::new("git")
            .args([
                "-C",
                &crates.display().to_string(),
                "rev-parse",
                "--short=12",
                "HEAD",
            ])
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .unwrap_or_default();
        match codegen::native::cut::cut(dir, &texts, &sha, &commit) {
            Ok(c) => {
                println!(
                    "gbaa-lift: cut {} functions into {} ({} fresh, {} merged)",
                    texts.len(),
                    dir.display(),
                    c.fresh.len(),
                    c.merged.len()
                );
                for (n, conflicts) in &c.merged {
                    println!("  merged {n}: {conflicts} conflicts");
                    if *conflicts > 0 {
                        ok = false;
                    }
                }
            }
            Err(e) => {
                eprintln!("gbaa-lift: --cut: {e}");
                ok = false;
            }
        }
    }
    if !lifted.holes.is_empty() {
        eprintln!(
            "gbaa-lift: {} hard holes; the crate won't build",
            lifted.holes.len()
        );
        ok = false;
    }
    if let Some((p, bars)) = bars {
        let v = codegen::native::metrics::check(&lifted.metrics, &bars);
        for (n, x, b) in &v.lowerable {
            println!("gbaa-lift: {name}: {n} is {x}, under its bar of {b}: lower it");
        }
        for f in &v.failures {
            eprintln!("gbaa-lift: {name}: {f} ({})", p.display());
        }
        if v.failures.is_empty() {
            println!(
                "gbaa-lift: {name}: every metric within its bar ({})",
                p.display()
            );
        } else {
            ok = false;
        }
    }
    if ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

/// `--frames`' `A-B` (from frame A through B, from 1) or `B` (1-B).
fn frame_span(s: &str) -> Option<(u64, u64)> {
    let (a, b) = match s.split_once('-') {
        Some((a, b)) => (a.parse().ok()?, b.parse().ok()?),
        None => (1, s.parse().ok()?),
    };
    (a >= 1 && a <= b).then_some((a, b))
}

/// `--find FIELD --route ROUTE [--frames A-B]`
/// ([`codegen::native::find_route`]): the route's presses in the
/// interpreter, and the functions that stored to the field from frame A
/// through B (the route's last checkpoint without `--frames`). Fails when
/// the field has no place in RAM to watch, or nothing stored to it.
fn find_on_route(
    rom: &[u8],
    field: &str,
    route: &Path,
    frames: Option<(u64, u64)>,
    names: &codegen::native::find_field::Names,
    spans: &[(u32, u32, u32)],
) -> ExitCode {
    use codegen::native::{find_field, find_route};
    let r = match route::Route::read(route, &route::Vars::from_env()) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("gbaa-lift: --route: {e}");
            return ExitCode::FAILURE;
        }
    };
    let (from, to) = frames.unwrap_or((1, r.frames()));
    let places = find_field::places(field, names);
    if places.is_empty() {
        eprintln!(
            "gbaa-lift: --find {field} --route: no global or datum holds it, so no place in RAM to watch"
        );
        return ExitCode::FAILURE;
    }
    let ranges: Vec<(u32, u32)> = places.iter().map(|&(lo, hi, _)| (lo, hi)).collect();
    let rom: &'static [u8] = Box::leak(rom.to_vec().into_boxed_slice());
    let stores = match find_route::watch(rom, &r.input, from, to, &ranges) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("gbaa-lift: --find {field} --route: {e}");
            return ExitCode::FAILURE;
        }
    };
    let at = format!("along {}, frames {from}-{to}", route.display());
    let naming = find_route::Naming {
        names,
        spans,
        places: &places,
    };
    print!("{}", find_route::report(field, &at, &stores, &naming));
    match stores.is_empty() {
        true => ExitCode::FAILURE,
        false => ExitCode::SUCCESS,
    }
}

/// `$GBAA_DATA`, default `~/.local/share/gbaa`; none without either.
fn data_dir() -> Option<PathBuf> {
    match std::env::var_os("GBAA_DATA") {
        Some(d) if !d.is_empty() => Some(PathBuf::from(d)),
        _ => std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share/gbaa")),
    }
}

/// The ROM with each word of `words` (its address, the ID) holding the
/// ID: a dense build's copy (`--fn-ids dense`).
fn dense_rom(rom: &[u8], words: &std::collections::BTreeMap<u32, u32>) -> Vec<u8> {
    let mut b = rom.to_vec();
    for (&a, &id) in words {
        let o = (a - 0x0800_0000) as usize;
        b[o..o + 4].copy_from_slice(&id.to_le_bytes());
    }
    b
}
