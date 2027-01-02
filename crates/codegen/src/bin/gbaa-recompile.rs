//! `gbaa-recompile ROM [OUT] [--name NAME] [--no-flag-liveness]
//! [--no-structured] [--no-dead-reg-writes] [--locals] [--callee-saves]
//! [--asm-text | --asm-comments] [--names FILE]...`: discover a ROM's code and write it as a
//! Rust crate to OUT (`just recompile`), by default `out/<name>`. The name
//! is the game's, the key its saves are filed under, baked into the build:
//! NAME, or else the ROM's file name, in the one form
//! ([`runtime::name::GameName`]: "Kirby & The Amazing Mirror" is
//! `kirby-the-amazing-mirror`). With `--no-flag-liveness`,
//! every flag write is kept (`Config::flag_liveness` off), for comparing
//! the two builds' exact states; with `--no-structured`, every function is
//! printed in v1 form (`Config::structured` off); `--no-dead-reg-writes`
//! turns off `Config::dead_reg_writes`, `--locals` turns on
//! `Config::locals`, and `--callee-saves` (with it) `Config::callee_saves`.
//! `--asm-text` prints each `insn!` marker's instruction as assembly, and
//! `--asm-comments` as a `// 0x0805_9810 push {r4, lr}` comment instead
//! (`Config::insn`). Each `--names FILE` layers a source map
//! ([`codegen::names`]) over the ones before, and the crate prints its
//! functions and data by name; with none, by address.
//!
//! `gbaa-recompile --messages-check ROM JSON`: decode every message of an
//! index game's table (`crates/codegen/text-tables.toml`, `[game.index]`)
//! and compare each with JSON, its decomp's text by bank and message
//! (tmc's `translations/USA.json`); exits 1 if any differ.
//!
//! `gbaa-recompile --fn-diff ROM OUT [--hand FILE KEYS] [FUNCS]`: write the
//! crate of the per-function differential runs (`just fn-diff`,
//! [`codegen::fn_diff`]): FUNCS functions (200) in every configuration.
//! With `--hand`, only KEYS (comma-separated hex) are picked, and a `hand`
//! form compiles FILE's fns in place of their generated code
//! ([`codegen::fn_diff::Opts::hand`]).
//!
//! `gbaa-recompile --print ROM KEY...`: print those functions to stdout
//! with registers in locals, no reloads after calls to functions that keep
//! r4-r11 ([`codegen::saves`]) and assembly text, as the readable form
//! starts from.
//!
//! `gbaa-recompile --saves ROM [KEY...]`: how many functions keep r4-r11
//! and sp ([`codegen::saves`]), why the others don't, and each KEY's
//! answer.
//!
//! `gbaa-recompile --summaries ROM [--names FILE]... [--names-dir DIR]
//! [--show N] [--callee-sets] [--allocators KEY,...] [KEY...]`: each function's parameters,
//! results and callee-saves ([`codegen::saves::summarize`]), checked
//! against the map's DWARF prototypes ([`codegen::saves::compare`]):
//! agree, disagree and no-prototype counts, the disagreements by category
//! with N of each (default 10, a sample spread over the list), and each
//! KEY's summary. With `--callee-sets`, an indirect call with a complete
//! callee set reads and leaves what its callees do
//! ([`codegen::native::callee_sets`], [`codegen::saves::summarize_sets`];
//! the function-address flow; `--allocators`: the program's allocators,
//! as a holes file's `allocators` names them, for the flow's allocation
//! sites), and the incomplete sets are counted by what
//! left them so ([`codegen::native::fnref::Lost`]), N of each.
//!
//! `gbaa-recompile --snapshots ROM FILE`: write to FILE the smallest
//! structured function of each shape ([`codegen::snapshot`], `just
//! snapshots`).
//!
//! `gbaa-recompile --sst OUT [PER_FILE [SEQS]]`: write a crate with one
//! generated fn per sampled SingleStepTests case, which checks each against
//! the expected state and the interpreter, and SEQS sequence cases (random
//! blocks and short functions of the suite's opcodes), checked against the
//! interpreter with their timing (`just sst-gen`).

#[path = "../../../armv4t/tests/common/sst.rs"]
#[allow(dead_code)]
mod sst;

use analysis::discovery::{Code, Discovery, Evidence, discover};
use analysis::ir::build::Builder;
use analysis::ir::constprop::Rom;
use analysis::program::ROM_BASE;
use armv4t::decode::{decode_arm, decode_thumb};
use armv4t::interp::Cpu;
use armv4t::sem::arm::execute;
use codegen::emit::{lib_head, pretty, write_crate, write_if_changed};
use codegen::func::{Clock, Config, Ctx, Func, GBlock, Insn, build_func, key};
use codegen::lower::{fn_name, hex, lower_func, lower_func_named};
use codegen::names::SourceMap;
use quote::{format_ident, quote};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// As it was compiled in, links and all: the factory builds a lane's tree
/// by a path that outlasts the tree's own.
fn crates_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .to_path_buf()
}

fn main() {
    codegen::init_workers();
    analysis::cap::require_cap("gbaa-recompile");
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.as_slice() {
        [flag, out, rest @ ..] if flag == "--sst" => {
            if rest.len() > 2 {
                usage()
            }
            let num = |i: usize, default: usize| {
                rest.get(i)
                    .map_or(default, |n| n.parse().unwrap_or_else(|_| usage()))
            };
            let (per_file, seqs) = (num(0, 100), num(1, 2000));
            sst_crate(Path::new(out), per_file, seqs);
        }
        [flag, rom, out, rest @ ..] if flag == "--fn-diff" => {
            let mut opts = codegen::fn_diff::Opts::default();
            let mut rest = rest;
            if let [flag, file, keys, more @ ..] = rest
                && flag == "--hand"
            {
                let keys = keys
                    .split(',')
                    .map(|k| u32::from_str_radix(k.trim_start_matches("0x"), 16).expect("KEY"))
                    .collect();
                opts.hand = Some((PathBuf::from(file), keys));
                rest = more;
            }
            match rest {
                [] => {}
                [n] => opts.funcs = n.parse().unwrap_or_else(|_| usage()),
                _ => usage(),
            }
            fn_diff(Path::new(rom), Path::new(out), opts);
        }
        [flag, rom_path, file] if flag == "--snapshots" => {
            let rom = std::fs::read(rom_path).unwrap_or_else(|e| panic!("{rom_path}: {e}"));
            let disc = discover(rom.clone());
            let ctx = Ctx::new(&rom, &disc);
            let r = codegen::emit::build_all(&ctx);
            let name = Path::new(rom_path).file_stem().unwrap().to_string_lossy();
            let text = codegen::snapshot::snapshots(&ctx, &r, &name);
            write_if_changed(Path::new(file), text).expect("writing the snapshots");
        }
        [flag, rom_path, keys @ ..] if flag == "--print" => {
            let rom = std::fs::read(rom_path).unwrap_or_else(|e| panic!("{rom_path}: {e}"));
            let disc = discover(rom.clone());
            let mut ctx = Ctx::new(&rom, &disc);
            ctx.cfg.locals = true;
            ctx.cfg.insn = Insn::Asm;
            ctx.cfg.callee_saves = true;
            ctx.prove_saves(&codegen::emit::build_all(&ctx).funcs);
            for k in keys {
                let k = u32::from_str_radix(k.trim_start_matches("0x"), 16).expect("KEY");
                let f = build_func(&ctx, k);
                println!("// 0x{k:08x}\n{}", pretty(lower_func(&ctx, &f)));
            }
        }
        [flag, rom_path, rest @ ..] if flag == "--summaries" => {
            let rom = std::fs::read(rom_path).unwrap_or_else(|e| panic!("{rom_path}: {e}"));
            summaries(&rom, rest);
        }
        [flag, rom_path, keys @ ..] if flag == "--saves" => {
            let rom = std::fs::read(rom_path).unwrap_or_else(|e| panic!("{rom_path}: {e}"));
            let disc = discover(rom.clone());
            saves(&rom, &disc, keys);
        }
        [flag, rom, json] if flag == "--messages-check" => {
            messages_check(Path::new(rom), Path::new(json))
        }
        [rom, rest @ ..] if !rom.starts_with("--") => {
            // OUT is optional: the first argument, if it isn't a switch.
            let (out, rest) = match rest {
                [out, rest @ ..] if !out.starts_with("--") => (Some(Path::new(out)), rest),
                _ => (None, rest),
            };
            let o = options(rest).unwrap_or_else(|| usage());
            recompile(Path::new(rom), out, o)
        }
        _ => usage(),
    }
}

/// The switches of a recompile.
struct Opts {
    /// [`FLAGS`].
    cfg: Config,
    /// Each `--names FILE`, in order.
    names: Vec<PathBuf>,
    /// `--name NAME`: the game's name, in place of the ROM's file name's.
    name: Option<String>,
}

/// The switches of a recompile: [`FLAGS`], each `--names FILE` in
/// order, the `--name NAME` and the `--timing` clock, instant if not given (what june plays, 2026-10-30).
/// `None` if one isn't known.
fn options(args: &[String]) -> Option<Opts> {
    let mut names = Vec::new();
    let mut name = None;
    let mut clock = Clock::Instant;
    let mut flags = Vec::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--names" => names.push(PathBuf::from(it.next()?)),
            "--name" => name = Some(it.next()?.clone()),
            "--timing" => {
                clock = match it.next()?.as_str() {
                    "exact" => Clock::Exact,
                    "static" => Clock::Static,
                    "instant" => Clock::Instant,
                    "native" => Clock::Native,
                    _ => return None,
                }
            }
            f if FLAGS.contains(&f) => flags.push(f),
            _ => return None,
        }
    }
    let has = |f: &str| flags.contains(&f);
    let cfg = Config {
        flag_liveness: !has("--no-flag-liveness"),
        structured: !has("--no-structured"),
        dead_reg_writes: !has("--no-dead-reg-writes"),
        locals: has("--locals"),
        insn: if has("--asm-comments") {
            Insn::Comment
        } else if has("--asm-text") {
            Insn::Asm
        } else {
            Insn::Debug
        },
        callee_saves: has("--callee-saves"),
        readable: false,
        clock,
        idle_exits: false,
    };
    Some(Opts { cfg, names, name })
}

fn usage() -> ! {
    eprintln!(
        "usage: gbaa-recompile ROM [OUT] [--name NAME] [--no-flag-liveness] [--no-structured] [--no-dead-reg-writes] [--locals] [--asm-text | --asm-comments] [--callee-saves] [--timing instant|static|exact|native] [--names FILE]... | \
         gbaa-recompile --messages-check ROM JSON | \
         gbaa-recompile --fn-diff ROM OUT [--hand FILE KEYS] [FUNCS] | \
         gbaa-recompile --print ROM KEY... | \
         gbaa-recompile --saves ROM [KEY...] | \
         gbaa-recompile --summaries ROM [--names FILE]... [--names-dir DIR] [--show N] [--callee-sets] [--allocators KEY,...] [KEY...] | \
         gbaa-recompile --snapshots ROM FILE | \
         gbaa-recompile --sst OUT [PER_FILE [SEQS]]"
    );
    std::process::exit(2);
}

/// The switches that turn one transformation off ([`Config`]).
const FLAGS: [&str; 7] = [
    "--no-flag-liveness",
    "--no-structured",
    "--no-dead-reg-writes",
    "--locals",
    "--asm-text",
    "--asm-comments",
    "--callee-saves",
];

/// `--messages-check ROM JSON`: every message the ROM's `[game.index]`
/// table holds against JSON's (`codegen::text::Messages::check`).
fn messages_check(rom: &Path, json: &Path) {
    let fail = |e: String| -> ! {
        eprintln!("gbaa-recompile: {e}");
        std::process::exit(2);
    };
    let rom = std::fs::read(rom).unwrap_or_else(|e| fail(format!("{}: {e}", rom.display())));
    let text =
        std::fs::read_to_string(json).unwrap_or_else(|e| fail(format!("{}: {e}", json.display())));
    let want = codegen::text::parse_json_banks(&text).unwrap_or_else(|e| fail(e));
    let sha = codegen::names::sha1_hex(&rom);
    let Some(m) = codegen::text::Table::messages_for_rom(&sha).unwrap_or_else(|e| fail(e)) else {
        fail(format!("no index table (or its file) for ROM sha1 {sha}"))
    };
    let (ok, bad) = m.check(&rom, &want);
    for (n, got) in bad.iter().take(20) {
        let (b, i) = ((n >> 8) as usize, (n & 0xff) as usize);
        println!("message 0x{n:04x}: want {:?}", want[b][i]);
        println!("               got  {got:?}");
    }
    println!("messages: {ok} match, {} differ", bad.len());
    if !bad.is_empty() {
        std::process::exit(1);
    }
}

/// The source map a recompile prints names from, or `--summaries` checks
/// against: `paths` layered, or with none, the map files in `dir` that name `rom` by sha1
/// ([`codegen::names::files_for`], the order they layer in). `None` if
/// neither gives a file. The lift reads the same summaries, so their check
/// stays.
fn source_map(rom: &[u8], mut paths: Vec<PathBuf>, dir: Option<&Path>) -> Option<SourceMap> {
    let fail = |e: String| -> ! {
        eprintln!("gbaa-recompile: {e}");
        std::process::exit(2);
    };
    let sha = codegen::names::sha1_hex(rom);
    if paths.is_empty()
        && let Some(dir) = dir
    {
        paths = codegen::names::files_for(dir, &sha)
            .unwrap_or_else(|e| fail(format!("{}: {e}", dir.display())));
    }
    (!paths.is_empty()).then(|| SourceMap::load(&sha, &paths).unwrap_or_else(|e| fail(e)))
}

/// `--saves`: how many functions keep r4-r11 and sp ([`codegen::saves`]),
/// why the rest don't, and for each of `keys`, its own answer.
fn saves(rom: &[u8], disc: &Discovery, keys: &[String]) {
    let ctx = Ctx::new(rom, disc);
    let funcs = codegen::emit::build_all(&ctx).funcs;
    let proof = codegen::saves::prove(&ctx, &funcs);
    // The reasons with their addresses taken out, most common first.
    let mut kinds: BTreeMap<String, usize> = BTreeMap::new();
    for w in proof.why.values() {
        let kind = w.split_once(": ").map_or(w.as_str(), |(_, k)| k);
        let kind = kind.split(" 0x").next().unwrap_or(kind);
        *kinds.entry(kind.to_string()).or_default() += 1;
    }
    let mut kinds: Vec<_> = kinds.into_iter().collect();
    kinds.sort_by_key(|(k, n)| (std::cmp::Reverse(*n), k.clone()));
    let called = funcs
        .iter()
        .filter(|f| f.calls.iter().any(|c| proof.kept.contains(c)));
    println!(
        "saves: {} of {} functions keep r4-r11 and sp; {} make a call to one",
        proof.kept.len(),
        funcs.len(),
        called.count()
    );
    for (k, n) in kinds {
        println!("  {n:6}  {k}");
    }
    for k in keys {
        let k = u32::from_str_radix(k.trim_start_matches("0x"), 16).expect("KEY");
        match proof.why.get(&k) {
            Some(w) => println!("0x{k:08x}: {w}"),
            None if proof.kept.contains(&k) => println!("0x{k:08x}: keeps them"),
            None => println!("0x{k:08x}: not a function"),
        }
    }
}

/// `--summaries`: every function's summary against its prototype
/// ([`codegen::saves::compare`]).
fn summaries(rom: &[u8], rest: &[String]) {
    let (mut paths, mut dir, mut show, mut keys) = (Vec::new(), None, 10, Vec::new());
    let mut with_sets = false;
    let mut allocs = std::collections::BTreeSet::new();
    let mut it = rest.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--callee-sets" => with_sets = true,
            "--allocators" => {
                for k in it.next().unwrap_or_else(|| usage()).split(',') {
                    allocs.insert(
                        u32::from_str_radix(k.strip_prefix("0x").unwrap_or(k), 16)
                            .unwrap_or_else(|_| usage()),
                    );
                }
            }
            "--names" => paths.push(PathBuf::from(it.next().unwrap_or_else(|| usage()))),
            "--names-dir" => dir = Some(PathBuf::from(it.next().unwrap_or_else(|| usage()))),
            "--show" => {
                show = it
                    .next()
                    .and_then(|n| n.parse().ok())
                    .unwrap_or_else(|| usage())
            }
            k => keys.push(
                u32::from_str_radix(k.trim_start_matches("0x"), 16).unwrap_or_else(|_| usage()),
            ),
        }
    }
    let names = source_map(rom, paths, dir.as_deref());
    let disc = discover(rom.to_vec());
    let ctx = Ctx::new(rom, &disc);
    let funcs = codegen::emit::build_all(&ctx).funcs;
    // Indirect calls with a complete callee set (native/indirect-call-args)
    // read and leave what their callees do: the function addresses
    // followed (codegen::native::fnref), which needs the frames, which
    // need summaries without them.
    let plain = codegen::saves::summarize(&ctx, &funcs);
    let t = std::time::Instant::now();
    let (flow, sets) = if with_sets {
        codegen::native::callee_sets(rom, &disc, &ctx, &funcs, &plain, &allocs)
    } else {
        Default::default()
    };
    let indirect: std::collections::BTreeSet<u32> = plain
        .by_entry
        .values()
        .flat_map(|s| s.indirect_sites.iter().copied())
        .collect();
    let with_set = indirect
        .iter()
        .filter(|a| flow.sites.contains_key(a))
        .count();
    let complete = indirect.iter().filter(|a| sets.contains_key(a)).count();
    let callees: usize = indirect
        .iter()
        .filter_map(|a| sets.get(a))
        .map(|s| s.len())
        .sum();
    if with_sets {
        println!(
            "callee sets (codegen::native::fnref, {:.1} s{}): {} indirect calls, {with_set} with a callee set, {complete} of them complete (on average {:.1} callees)",
            t.elapsed().as_secs_f64(),
            match (flow.unsettled, flow.over) {
                (true, Some((t, n))) => {
                    format!(", didn't settle: {t} tokens held, over its bound, after {n} runs")
                }
                (true, None) => ", didn't settle".to_string(),
                _ => String::new(),
            },
            indirect.len(),
            callees as f64 / complete.max(1) as f64,
        );
        // What keeps the rest incomplete, with a sample of each (the
        // calling function, its name where the map has one).
        let caller: std::collections::BTreeMap<u32, u32> = plain
            .by_entry
            .iter()
            .flat_map(|(&f, s)| s.indirect_sites.iter().map(move |&a| (a, f)))
            .collect();
        for why in codegen::native::fnref::Lost::ALL {
            let hit: Vec<(u32, usize)> = indirect
                .iter()
                .filter_map(|a| {
                    let s = flow.sites.get(a)?;
                    (s.lost == Some(why)).then_some((*a, s.callees.len()))
                })
                .collect();
            println!("  {:6}  incomplete: {}", hit.len(), why.text());
            let step = (hit.len() / show.max(1)).max(1);
            for (a, n) in hit.iter().step_by(step).take(show) {
                let f = caller.get(a).copied().unwrap_or(0);
                let name = names
                    .as_ref()
                    .and_then(|m| m.functions.get(&f))
                    .map_or("", |i| i.name.as_str());
                println!("          0x{a:08x} in 0x{f:08x} {name}: {n} callees");
            }
        }
        let none = indirect.len() - with_set;
        println!("  {none:6}  no callee set: the run never reached the call");
    } else {
        println!(
            "callee sets: not followed (--callee-sets); {} indirect calls, each taken to read r0-r3",
            indirect.len()
        );
    }
    let sums = if with_sets {
        codegen::saves::summarize_sets(&ctx, &funcs, codegen::saves::Assume::default(), &sets)
    } else {
        plain.clone()
    };
    let all = &sums.by_entry;
    let n = |f: &dyn Fn(&codegen::saves::Summary) -> bool| all.values().filter(|s| f(s)).count();
    println!(
        "summaries: {} functions in {} runs; {} keep r4-r11 and sp, {} with no hole; \
         {} read a parameter, {} return a result a caller reads",
        all.len(),
        sums.runs,
        n(&|s| s.keeps),
        n(&|s| s.holes.is_empty() && s.undefined_reads.is_empty()),
        n(&|s| s.params != 0),
        n(&|s| s.results != 0),
    );
    let regs = |m: u16| {
        let v: Vec<String> = (0..16)
            .filter(|r| m & 1 << r != 0)
            .map(|r| format!("r{r}"))
            .collect();
        if v.is_empty() {
            "-".to_string()
        } else {
            v.join(",")
        }
    };
    if let Some(m) = &names {
        // Trusting indirect calls to read only what C passes them.
        let trusting = codegen::saves::Assume { indirect_params: 0 };
        let t = codegen::saves::summarize_with(&ctx, &funcs, trusting);
        let t = codegen::saves::compare(&t, m);
        println!(
            "dwarf, trusting indirect calls to read nothing: {} agree, {} disagree",
            t.agree.len(),
            t.disagree.len()
        );
        for cat in codegen::saves::Category::ALL {
            let n = t
                .disagree
                .iter()
                .filter(|v| v.why.iter().any(|(c, _)| *c == cat));
            println!("  {:6}  {}", n.count(), cat.text());
        }
        if with_sets {
            let p = codegen::saves::compare(&plain, m);
            println!(
                "dwarf, without callee sets (every indirect call reading r0-r3): {} agree, {} disagree",
                p.agree.len(),
                p.disagree.len()
            );
        }
        let c = codegen::saves::compare(&sums, m);
        println!(
            "dwarf: {} agree, {} disagree, {} no prototype, {} prototype unreadable",
            c.agree.len(),
            c.disagree.len(),
            c.no_proto,
            c.unreadable
        );
        for cat in codegen::saves::Category::ALL {
            let hit: Vec<_> = c
                .disagree
                .iter()
                .filter_map(|v| Some((v, v.why.iter().find(|(c, _)| *c == cat)?)))
                .collect();
            println!("  {:6}  {}", hit.len(), cat.text());
            // A sample spread over the list, for checking by hand.
            let step = (hit.len() / show.max(1)).max(1);
            for (v, (_, why)) in hit.iter().step_by(step).take(show) {
                println!(
                    "          0x{:08x} {}: {why}  [{}]",
                    v.entry, v.name, v.proto
                );
            }
        }
    }
    for k in keys {
        let Some(s) = sums.get(k) else {
            println!("0x{k:08x}: not a function");
            continue;
        };
        println!(
            "0x{k:08x}: params {} results {} defines {} read after {} passed after {} keeps {} returns {}",
            regs(s.params as u16),
            regs(s.results),
            regs(s.defines()),
            regs(s.read_after),
            regs(s.passed_after),
            s.keeps,
            s.returns
        );
        for (r, c) in &s.causes {
            match sums.root(k, *r) {
                Some((f, root)) if root != *c => {
                    println!("  r{r}: {c:x?}, from 0x{f:08x}'s {root:x?}")
                }
                _ => println!("  r{r}: {c:x?}"),
            }
        }
        for ((at, r), c) in &s.undefined_reads {
            println!("  reads r{r} at 0x{at:08x}, undefined by {c:x?}");
        }
        for h in &s.holes {
            println!("  hole: {h}");
        }
        if let Some(m) = &names
            && let Some(p) = m.functions.get(&k).and_then(|i| i.proto.as_deref())
        {
            println!("  proto: {p}");
        }
    }
}

/// Recompile the ROM at `rom_path` into `out`, by default `out/<name>`,
/// the game's name: `--name`'s, or else the ROM's file name's, in the one
/// form ([`runtime::name::GameName`]). The build carries that name.
fn recompile(rom_path: &Path, out: Option<&Path>, o: Opts) {
    let Opts {
        cfg,
        names,
        name: game,
    } = o;
    let game = match &game {
        Some(n) => n.clone(),
        None => rom_path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default(),
    };
    let game = runtime::name::GameName(&game).to_string();
    let default_out = Path::new("out").join(&game);
    let out = out.unwrap_or(&default_out);
    let rom = std::fs::read(rom_path).unwrap_or_else(|e| panic!("{}: {e}", rom_path.display()));
    let names = source_map(&rom, names, None);
    let t = std::time::Instant::now();
    let disc = codegen::pass_cache::discover(&rom, &[]);
    eprintln!(
        "discovery: {} functions, {} instructions in {:.1?}",
        disc.funcs.len(),
        disc.code.len(),
        t.elapsed()
    );
    let name = out
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "rom".into());
    let frames = codegen::variants::FRAMES;
    let r = write_crate(
        out,
        &name,
        &game,
        &crates_dir(),
        &rom,
        &disc,
        frames,
        cfg,
        names.as_ref(),
    )
    .unwrap_or_else(|e| {
        eprintln!("gbaa-recompile: {}: {e}", out.display());
        std::process::exit(1);
    });
    let report = std::fs::read_to_string(out.join("report.txt")).unwrap();
    print!("{report}");
    eprintln!(
        "wrote {} ({} functions) in {:.1?}",
        out.display(),
        r.funcs.len(),
        t.elapsed()
    );
}

fn fn_diff(rom_path: &Path, out: &Path, opts: codegen::fn_diff::Opts) {
    let rom = std::fs::read(rom_path).unwrap_or_else(|e| panic!("{}: {e}", rom_path.display()));
    let rom: &'static [u8] = rom.leak();
    let t = std::time::Instant::now();
    let disc = discover(rom.to_vec());
    let name = out
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "rom".into());
    let what = codegen::fn_diff::write(out, &name, &crates_dir(), rom, &disc, &opts)
        .expect("writing the crate");
    println!("{what}");
    eprintln!("wrote {} in {:.1?}", out.display(), t.elapsed());
}

/// The SingleStepTests crate: `per_file` cases spread evenly over each
/// file, each built as a one-instruction block and lowered as its own fn,
/// and `seqs` sequence cases ([`seq_cases`]).
fn sst_crate(out: &Path, per_file: usize, seqs: usize) {
    let dir = sst::data_dir();
    let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("{}: {e} (run `just fetch-tests`)", dir.display()))
        .map(|e| e.unwrap().path())
        .filter(|p| p.to_string_lossy().ends_with(".json.bin"))
        .collect();
    files.sort();
    let disc = Discovery::default();
    let src = out.join("src");
    std::fs::create_dir_all(&src).unwrap();
    let (mut mods, mut cases) = (Vec::new(), Vec::new());
    let mut pools = [Pool::default(), Pool::default()];
    for (fi, path) in files.iter().enumerate() {
        let name = path
            .file_name()
            .unwrap()
            .to_string_lossy()
            .trim_end_matches(".json.bin")
            .to_string();
        let all = sst::read_file(path);
        for (i, c) in all.iter().enumerate() {
            let thumb = sst::to_cpu(&c.initial).thumb();
            let pool = &mut pools[thumb as usize];
            if i % 8 == 0 {
                pool.opcodes
                    .push(if thumb { c.opcode & 0xFFFF } else { c.opcode });
            }
            if i % 500 == 0 {
                pool.states.push(sst::to_cpu(&c.initial));
            }
        }
        let step = (all.len() / per_file).max(1);
        let mut fns = Vec::new();
        for (ci, c) in all.iter().enumerate().step_by(step).take(per_file) {
            let cpu = sst::to_cpu(&c.initial);
            let (at, thumb) = (c.base_addr, cpu.thumb());
            let instr = if thumb {
                decode_thumb(c.opcode as u16, at)
            } else {
                decode_arm(c.opcode, at)
            };
            let mut b = Builder::new(at, thumb);
            b.begin_insn(at);
            execute(&mut b, at, thumb, instr);
            let next = at.wrapping_add(if thumb { 2 } else { 4 });
            let mut block = b.finish(next);
            block.optimize(Rom::NONE);
            let k = key(at, thumb);
            let gb = GBlock {
                key: k,
                block,
                insns: vec![(at, instr)],
                end: next,
            };
            let f = Func {
                entry: k,
                blocks: BTreeMap::from([(k, gb)]),
                overlay: None,
                variants: Default::default(),
                stubs: Default::default(),
                calls: Default::default(),
            };
            let fname = format_ident!("c{}", ci);
            let ctx = Ctx::new(&[], &disc);
            fns.push(lower_func_named(&ctx, &f, &fname));
            let m = format_ident!("f{:02}", fi);
            cases.push(quote!((#name, #ci, #m::#fname)));
        }
        let m = format_ident!("f{:02}", fi);
        let file = quote! {
            use crate::prelude::*;
            #(#fns)*
        };
        write_if_changed(&src.join(format!("{m}.rs")), pretty(file)).unwrap();
        mods.push(m);
    }
    let (seq_mods, seq_list) = seq_cases(&src, &out.join("image.bin"), &pools, seqs);
    mods.extend(seq_mods);
    let head = lib_head(
        quote!(crate::rt),
        {
            let game = codegen::emit::readable_impl(quote!(M<'_>), Clock::Exact);
            quote!(
                pub type M<'a> = crate::Sst<'a>;
                #game
                /// No table: an indirect call always unwinds.
                pub fn call(_m: &mut M<'_>, key: u32) -> Flow {
                    Flow::Jump(key)
                }
                /// Nor a dispatcher: a call that came back elsewhere unwinds.
                pub fn settle(_m: &mut M<'_>, key: u32, _ret: u32, _sp0: u32) -> u32 {
                    key
                }
                /// Nor IRQs taken in the tick: a yield unwinds.
                pub fn yield_at(_m: &mut M<'_>, key: u32) -> Option<u32> {
                    Some(key)
                }
            )
        },
        Clock::Exact,
    );
    let (n, n_seqs) = (cases.len(), seq_list.len());
    let lib = quote! {
        //! Generated by `gbaa-recompile --sst`. Don't edit.
        #![allow(unused, clippy::all, non_snake_case)]
        #head
        pub mod rt;
        pub use rt::{CaseFn, Seq, Sst};
        #(mod #mods;)*
        /// (file, case index, fn).
        pub static CASES: [(&str, usize, CaseFn); #n] = [#(#cases),*];
        pub static SEQS: [Seq; #n_seqs] = [#(#seq_list),*];
    };
    write_if_changed(&src.join("lib.rs"), pretty(lib)).unwrap();
    let harness = crates_dir().join("armv4t/tests/common/sst.rs");
    write_if_changed(
        &src.join("main.rs"),
        include_str!("../../sst-gen/main.rs").replace("HARNESS", &harness.display().to_string()),
    )
    .unwrap();
    write_if_changed(&src.join("rt.rs"), include_str!("../../sst-gen/rt.rs")).unwrap();
    write_if_changed(&src.join("seq.rs"), include_str!("../../sst-gen/seq.rs")).unwrap();
    let path = |c: &str| crates_dir().join(c).display().to_string();
    write_if_changed(
        &out.join("Cargo.toml"),
        format!(
            r#"# Generated by gbaa-recompile --sst. Don't edit.
[package]
name = "gbaa-sst-gen"
version = "0.1.0"
edition = "2024"
publish = false

[workspace]

[dependencies]
armv4t = {{ path = "{}" }}
runtime = {{ path = "{}" }}

[profile.release]
debug = false
incremental = false
"#,
            path("armv4t"),
            path("runtime")
        ),
    )
    .unwrap();
    eprintln!(
        "wrote {} ({n} cases from {} files, {n_seqs} sequences)",
        out.display(),
        files.len()
    );
}

/// Opcodes and initial states from every file, sampled, for one state
/// (as `sst_ir`'s block test samples them).
#[derive(Default)]
struct Pool {
    opcodes: Vec<u32>,
    states: Vec<Cpu>,
}

/// xorshift64, for reproducible picks.
struct Rng(u64);

impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n as u64) as usize
    }
}

/// Where the sequences' code starts in the image, and the room each has.
const SEQ_BASE: u32 = 0x0800_1000;
const SEQ_ROOM: u32 = 0x100;
/// Sequence cases per generated module.
const SEQS_PER_MOD: usize = 250;

/// `b<cond>` from `from` to `to`.
fn branch(thumb: bool, cond: u32, from: u32, to: u32) -> u32 {
    if thumb {
        0xD000 | cond << 8 | (to.wrapping_sub(from + 4) >> 1 & 0xFF)
    } else {
        cond << 28 | 0x0A00_0000 | (to.wrapping_sub(from + 8) >> 2 & 0x00FF_FFFF)
    }
}

/// `cpu` as a constant expression.
fn cpu_expr(c: &Cpu) -> proc_macro2::TokenStream {
    let words = |w: &[u32]| {
        let w = w.iter().map(|&x| hex(x));
        quote!([#(#w),*])
    };
    let (r, spsr) = (words(&c.r), words(&c.spsr));
    let banks = c.banks.iter().map(|b| words(b));
    let (pc, cpsr) = (hex(c.pc), hex(c.cpsr));
    quote!(armv4t::interp::Cpu {
        r: #r,
        pc: #pc,
        cpsr: #cpsr,
        banks: [#(#banks),*],
        spsr: #spsr,
    })
}

/// The sequence cases (`docs/structured-codegen-design.md`, "Validation"):
/// `n` of them, alternately a block of 2 to 6 random opcodes from `pools`
/// and a function of 2 to 4 blocks of 1 to 4, each ending in a `b<cond>` to
/// one of them or to the `bx lr` after the last. Their code goes in an
/// image at the cartridge's start, written to `image_path` for the crate's
/// bus to read; each is built by `build_func` (so with the timing ops,
/// const-prop from the image and flag liveness, as a ROM's code is) and
/// lowered under its entry's name into modules in `src`. The modules and
/// the `Seq` list.
fn seq_cases(
    src: &Path,
    image_path: &Path,
    pools: &[Pool; 2],
    n: usize,
) -> (Vec<proc_macro2::Ident>, Vec<proc_macro2::TokenStream>) {
    let mut rng = Rng(0x2545_F491_4F6C_DD1D);
    let mut image = vec![0u8; (SEQ_BASE - ROM_BASE) as usize + n * SEQ_ROOM as usize];
    let mut cases = Vec::new();
    for i in 0..n {
        let thumb = rng.below(2) == 1;
        let pool = &pools[thumb as usize];
        let size = if thumb { 2 } else { 4 };
        let at = SEQ_BASE + i as u32 * SEQ_ROOM;
        let op = |rng: &mut Rng| pool.opcodes[rng.below(pool.opcodes.len())];
        let mut code = Vec::new();
        let kind = if i % 2 == 0 {
            let len = 2 + rng.below(5);
            code.extend((0..len).map(|_| op(&mut rng)));
            "blocks of 2 to 6"
        } else {
            let bodies: Vec<Vec<u32>> = (0..2 + rng.below(3))
                .map(|_| (0..1 + rng.below(4)).map(|_| op(&mut rng)).collect())
                .collect();
            let mut starts = Vec::new();
            let mut a = at;
            for b in &bodies {
                starts.push(a);
                a += size * (b.len() as u32 + 1);
            }
            starts.push(a);
            for b in &bodies {
                code.extend(b);
                let from = at + size * code.len() as u32;
                let to = starts[rng.below(starts.len())];
                // Thumb's cond 1110 is undefined, 1111 a `swi`.
                let cond = rng.below(if thumb { 14 } else { 15 }) as u32;
                code.push(branch(thumb, cond, from, to));
            }
            code.push(if thumb { 0x4770 } else { 0xE12F_FF1E });
            "functions of 2 to 4 blocks"
        };
        let o = (at - ROM_BASE) as usize;
        for (j, w) in code.iter().enumerate() {
            let s = size as usize;
            image[o + j * s..o + (j + 1) * s].copy_from_slice(&w.to_le_bytes()[..s]);
        }
        let mut cpu = pool.states[rng.below(pool.states.len())].clone();
        cpu.pc = at;
        cases.push((kind, at, thumb, cpu, code.len() as u32));
    }
    write_if_changed(image_path, &image).unwrap();

    let (mut mods, mut list) = (Vec::new(), Vec::new());
    for (mi, chunk) in cases.chunks(SEQS_PER_MOD).enumerate() {
        let m = format_ident!("s{:02}", mi);
        let mut fns = Vec::new();
        for &(kind, at, thumb, ref cpu, len) in chunk {
            let size = if thumb { 2 } else { 4 };
            let entry = key(at, thumb);
            let mut disc = Discovery::default();
            disc.funcs.insert(entry, Evidence::Confirmed);
            for j in 0..len {
                let code = Code {
                    size,
                    thumb,
                    evidence: Evidence::Confirmed,
                };
                disc.code.insert(at + size * j, code);
            }
            let ctx = Ctx::new(&image, &disc);
            let f = build_func(&ctx, entry);
            fns.push(lower_func(&ctx, &f));
            let blocks = f.blocks.values().map(|gb| {
                let (a, e) = (hex(gb.key & !1), hex(gb.end));
                quote!((#a, #e))
            });
            let (e, name, cpu) = (hex(entry), fn_name(entry), cpu_expr(cpu));
            list.push(quote!(Seq {
                kind: #kind,
                entry: #e,
                cpu: #cpu,
                blocks: &[#(#blocks),*],
                f: #m::#name,
            }));
        }
        let file = quote! {
            use crate::prelude::*;
            #(#fns)*
        };
        write_if_changed(&src.join(format!("{m}.rs")), pretty(file)).unwrap();
        mods.push(m);
    }
    (mods, list)
}
