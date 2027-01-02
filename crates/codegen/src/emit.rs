//! Writing the generated crate: `out/<name>/` with its own `[workspace]`, the code as a
//! library, the dispatch table, a `main` (the desktop) and a report.
//!
//! Code the ROM copies into IWRAM is recompiled too (decision 7): each
//! block of its functions, and each version of a block the code patches
//! ([`crate::variants`]), is an overlay, with its own guard in `OVERLAYS`;
//! its blocks are in `RAM_BLOCKS`.

use crate::func::{Clock, Config, Ctx, Func, Plan, build_func, exits};
use crate::lower::{V1, fn_name, hex, lower_func_checked, plan_or_why};
use crate::names::SourceMap;
use analysis::discovery::{Discovery, Overlay, overlays};
use analysis::ir::Op;
use proc_macro2::TokenStream;
use quote::quote;
use runtime::dispatch::Extent;
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::Path;

/// Functions per generated module, so rustc can spread them over codegen
/// units.
pub const PER_MODULE: usize = 256;

/// A statement [`pretty`] prints as the comment `// …`.
pub(crate) fn note(s: &str) -> TokenStream {
    quote!(note!(#s);)
}

/// Format a token stream as a Rust file, each [`note`] as a comment.
pub fn pretty(tokens: TokenStream) -> String {
    let file: syn::File = syn::parse2(tokens.clone())
        .unwrap_or_else(|e| panic!("generated code doesn't parse: {e}\n{tokens}"));
    comments(prettyplease::unparse(&file))
}

/// `text` with each `note!("…");` statement, alone on its line or
/// wrapped over several, as the comment `// …`, indented the same.
fn comments(text: String) -> String {
    if !text.contains("note!(") {
        return text;
    }
    let mut out = String::with_capacity(text.len());
    let mut lines = text.split_inclusive('\n');
    while let Some(line) = lines.next() {
        let t = line.trim();
        let indent = &line[..line.len() - line.trim_start().len()];
        let lit = match t.strip_prefix("note!(") {
            Some("") => {
                // Wrapped: the literal, then `);`.
                let (lit, close) = (lines.next().unwrap_or(""), lines.next().unwrap_or(""));
                assert_eq!(close.trim(), ");", "a wrapped note! in {text}");
                lit.trim().to_string()
            }
            Some(r) => match r.strip_suffix(");") {
                Some(lit) => lit.to_string(),
                None => {
                    out.push_str(line);
                    continue;
                }
            },
            None => {
                out.push_str(line);
                continue;
            }
        };
        let lit: syn::LitStr = syn::parse_str(&lit).expect("a note!'s literal");
        out.push_str(indent);
        out.push_str("// ");
        out.push_str(&lit.value());
        out.push('\n');
    }
    out
}

/// Write `bytes` to `path` unless it already holds exactly them, so an
/// unchanged file keeps its mtime and cargo doesn't rebuild its crate.
pub fn write_if_changed(path: &Path, bytes: impl AsRef<[u8]>) -> std::io::Result<()> {
    let bytes = bytes.as_ref();
    if std::fs::read(path).is_ok_and(|old| old == bytes) {
        return Ok(());
    }
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    std::fs::write(path, bytes)
}

/// The files one recompile writes, each only if its bytes changed
/// ([`write_if_changed`]), so that afterwards [`Files::prune`] deletes the
/// files an earlier run wrote that this one didn't.
#[derive(Default)]
pub struct Files(std::collections::HashSet<std::path::PathBuf>);

impl Files {
    /// Write `bytes` to `path` if they differ from what it holds.
    pub fn write(&mut self, path: &Path, bytes: impl AsRef<[u8]>) -> std::io::Result<()> {
        write_if_changed(path, bytes)?;
        self.0.insert(path.to_path_buf());
        Ok(())
    }

    /// Delete every file under `dir` this didn't write, and the
    /// directories that leaves empty.
    pub fn prune(&self, dir: &Path) -> std::io::Result<()> {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return Ok(());
        };
        for e in entries {
            let e = e?;
            let p = e.path();
            // A link is a file here: pruning never follows it.
            if e.file_type()?.is_dir() {
                self.prune(&p)?;
                if std::fs::read_dir(&p)?.next().is_none() {
                    std::fs::remove_dir(&p)?;
                }
            } else if !self.0.contains(&p) {
                std::fs::remove_file(&p)?;
            }
        }
        Ok(())
    }
}

/// What a recompile made.
pub struct Recompiled {
    pub funcs: Vec<Func>,
    /// Every dispatch key, with the function that owns it: each function's
    /// entry, and every block start of the functions printed in v1 form.
    pub table: BTreeMap<u32, u32>,
    /// The block starts of the structured functions that aren't keys,
    /// with where each ticks: the dispatcher doesn't call them, but counts
    /// the interpreter reaching one as a resume rather than a seed.
    pub inner: BTreeMap<u32, Extent>,
    /// Why each function printed in v1 form is, by entry.
    pub v1: BTreeMap<u32, V1>,
    /// Discovered instructions no block covers, as (address, thumb).
    pub uncovered: Vec<(u32, bool)>,
    /// How far each block of `table` runs to its tick, in its owner, for
    /// the block-timed interpreter (`runtime::dispatch::run_blocks`).
    pub extents: BTreeMap<u32, Extent>,
}

/// Build every function discovery found.
pub fn build_all(ctx: &Ctx) -> Recompiled {
    let funcs: Vec<Func> = ctx.entries.iter().map(|&e| build_func(ctx, e)).collect();
    let v1: BTreeMap<u32, V1> = funcs
        .iter()
        .filter_map(|f| Some((f.entry, plan_or_why(ctx, f).err()?)))
        .collect();
    let (table, inner) = keys(&funcs, |f| !v1.contains_key(&f.entry));
    let mut covered = std::collections::HashSet::new();
    for f in &funcs {
        for gb in f.blocks.values() {
            covered.extend(gb.insns.iter().map(|(a, _)| (*a, gb.block.thumb)));
        }
    }
    let uncovered = ctx
        .disc
        .code
        .iter()
        .map(|(&a, c)| (a, c.thumb))
        .filter(|x| !covered.contains(x))
        .collect();
    let owners: BTreeMap<u32, &Func> = funcs.iter().map(|f| (f.entry, f)).collect();
    let extents = table
        .iter()
        .map(|(&k, f)| (k, extent(ctx, &owners[f].blocks[&k])))
        .collect();
    let inner = inner
        .iter()
        .map(|(&k, f)| (k, extent(ctx, &owners[f].blocks[&k])))
        .collect();
    Recompiled {
        funcs,
        table,
        inner,
        v1,
        uncovered,
        extents,
    }
}

/// The ROM ranges (start, end) const-prop folded loads from in `funcs`
/// (`runtime::dispatch::Code::folded`): every load whose address is a
/// constant the cartridge holds ([`Ctx::cart`]; const-prop folds exactly
/// those), at its `0x08` address, sorted, touching ranges merged.
pub fn folded(ctx: &Ctx, funcs: &[Func]) -> Vec<(u32, u32)> {
    let mut loads = Vec::new();
    for f in funcs {
        baked_loads(ctx, f, &mut loads);
    }
    merge(loads)
}

/// Pushes onto `out` the ROM ranges const-prop folded loads from in `f`
/// ([`folded`]'s), unsorted.
fn baked_loads(ctx: &Ctx, f: &Func, out: &mut Vec<(u32, u32)>) {
    let rom = ctx.cart();
    for gb in f.blocks.values() {
        let insts = &gb.block.insts;
        for i in insts {
            let Op::Load { width, addr } = i.op else {
                continue;
            };
            let (Op::Const(a) | Op::Pool(a)) = insts[addr.index()].op else {
                continue;
            };
            if rom.load(width, a).is_some() {
                let a = 0x0800_0000 | a & 0x01FF_FFFF & !(width.bytes() - 1);
                out.push((a, a + width.bytes()));
            }
        }
    }
}

/// `ranges` sorted, touching ones merged.
fn merge(mut ranges: Vec<(u32, u32)>) -> Vec<(u32, u32)> {
    ranges.sort_unstable();
    let mut out: Vec<(u32, u32)> = Vec::new();
    for (a, b) in ranges {
        match out.last_mut() {
            Some(last) if a <= last.1 => last.1 = last.1.max(b),
            _ => out.push((a, b)),
        }
    }
    out
}

/// One compiled function's ROM bytes (`runtime::dispatch::FnBytes`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FnRec {
    pub entry: u32,
    pub hash: u64,
    /// At `0x08` addresses, sorted and merged.
    pub ranges: Vec<(u32, u32)>,
    /// Indices of its direct callees in the list.
    pub calls: Vec<u32>,
    /// Its block starts, sorted.
    pub keys: Vec<u32>,
}

/// Every function of `all`'s ROM bytes, sorted by entry
/// (`runtime::dispatch::stale`): the ROM instructions of its blocks, the
/// ROM stubs it calls through and its baked loads, hashed in `rom`; its
/// direct callees; and its block starts.
/// IWRAM code needs no bytes here: its overlays' guards check them.
pub fn fn_bytes(rom: &[u8], all: &[(&Ctx, &Func)]) -> Vec<FnRec> {
    let in_rom = |a: u32| (0x0800_0000..0x0E00_0000).contains(&a);
    let at = |a: u32| 0x0800_0000 | a & 0x01FF_FFFF;
    let mut order: Vec<usize> = (0..all.len()).collect();
    order.sort_by_key(|&i| all[i].1.entry);
    let mut index: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
    for (n, &i) in order.iter().enumerate() {
        index.entry(all[i].1.entry).or_default().push(n as u32);
    }
    order
        .iter()
        .map(|&i| {
            let (ctx, f) = all[i];
            let mut ranges = Vec::new();
            for gb in f.blocks.values() {
                let n = if gb.block.thumb { 2 } else { 4 };
                ranges.extend(
                    gb.insns
                        .iter()
                        .filter(|(a, _)| in_rom(*a))
                        .map(|(a, _)| (at(*a), at(*a) + n)),
                );
            }
            ranges.extend(f.stubs.iter().filter(|&&k| in_rom(k)).map(|&k| {
                let a = at(k & !1);
                (a, a + if k & 1 != 0 { 2 } else { 4 })
            }));
            baked_loads(ctx, f, &mut ranges);
            let ranges = merge(ranges);
            let hash = runtime::dispatch::fn_hash(rom, &ranges).expect("its bytes are in the ROM");
            let mut calls: Vec<u32> = f
                .calls
                .iter()
                .flat_map(|e| index.get(e).into_iter().flatten().copied())
                .collect();
            calls.sort_unstable();
            calls.dedup();
            FnRec {
                entry: f.entry,
                hash,
                ranges,
                calls,
                keys: f.blocks.keys().copied().collect(),
            }
        })
        .collect()
}

/// The dispatch keys of `funcs`, each with the function it runs in, and
/// the block starts of the structured ones that aren't keys, each with a
/// function that has it: every function's entry, then the first v1
/// function to claim a shared block. A structured function is only ever
/// called at its entry.
pub fn keys(
    funcs: &[Func],
    structured: impl Fn(&Func) -> bool,
) -> (BTreeMap<u32, u32>, BTreeMap<u32, u32>) {
    let mut table = BTreeMap::new();
    for f in funcs {
        table.insert(f.entry, f.entry);
    }
    let mut inner = BTreeMap::new();
    for f in funcs {
        let s = structured(f);
        for &k in f.blocks.keys() {
            if s {
                inner.entry(k).or_insert(f.entry);
            } else {
                table.entry(k).or_insert(f.entry);
            }
        }
    }
    inner.retain(|k, _| !table.contains_key(k));
    (table, inner)
}

/// Where `gb` ticks: after its instructions, or the first that leaves the
/// straight line, and a `bx rN` stub its call runs on the same tick.
fn extent(ctx: &Ctx, gb: &crate::func::GBlock) -> Extent {
    let stub = exits(ctx, gb)
        .iter()
        .find_map(|x| match x.plan {
            Plan::CallVia { stub, .. } => Some(stub),
            _ => None,
        })
        .unwrap_or(0);
    Extent {
        len: gb.insns.len() as u16,
        stub,
    }
}

/// The prelude and `insn!`: what every generated crate's `lib.rs` starts
/// with. `rt` is the path of the dispatch helpers; `alias` defines `M`, the
/// machine type generated fns take.
pub fn lib_head(rt: TokenStream, alias: TokenStream) -> TokenStream {
    quote! {
        /// Marks where each guest instruction starts. Expands to nothing.
        macro_rules! insn {
            ($($t:tt)*) => {};
        }

        pub mod prelude {
            pub use #rt::{self as rt, Flow};
            pub use armv4t::interp::{Bus as _, Exit};
            pub use armv4t::sem::prim::{self, MulKind};
            pub use armv4t::sem::{Flag, PsrMask, Reg, ShiftType, Width};
            #alias
        }
    }
}

/// The ROM crate's prelude additions to [`lib_head`]: `M`, and the calls
/// through its own table.
pub fn rom_alias() -> TokenStream {
    quote! {
        pub type M = runtime::Machine<crate::P>;
        /// An indirect call through this ROM's table.
        #[inline]
        pub fn call(m: &mut M, key: u32) -> Flow {
            // SAFETY: the main crate defines `gbaa_code` as a `Code<P>`.
            rt::call(m, unsafe { &crate::CODE }, key)
        }
        /// A call that came back at `key`, run on to its return site
        /// `ret` (`rt::settle`).
        #[inline]
        pub fn settle(m: &mut M, key: u32, ret: u32, sp0: u32) -> u32 {
            // SAFETY: as in `call`.
            rt::settle(m, unsafe { &crate::CODE }, key, ret, sp0)
        }
        /// A tick found an IRQ takeable or the CPU halted at `key`: take it
        /// here (`rt::yield_at`); `Some` to unwind with.
        #[inline]
        pub fn yield_at(m: &mut M, key: u32) -> Option<u32> {
            // SAFETY: as in `call`.
            rt::yield_at(m, unsafe { &crate::CODE }, key)
        }
    }
}

/// Guest instructions per part crate, at most (a function is never split).
/// rustc's memory grows with a crate's size and cargo builds parts side by
/// side, so a big ROM builds in several smaller crates: Emerald's 815k
/// instructions in one crate took over 16 GB.
pub const PART_INSNS: usize = 20_000;

/// The functions, each with the context it was built in, cut into parts of
/// at most [`PART_INSNS`] instructions, in order.
pub fn parts<'a>(funcs: &[(&'a Ctx<'a>, &'a Func)]) -> Vec<Vec<(&'a Ctx<'a>, &'a Func)>> {
    let mut out: Vec<Vec<_>> = vec![Vec::new()];
    let mut n = 0;
    for &(c, f) in funcs {
        let k: usize = f.blocks.values().map(|gb| gb.insns.len()).sum();
        if n > 0 && n + k > PART_INSNS {
            out.push(Vec::new());
            n = 0;
        }
        out.last_mut().unwrap().push((c, f));
        n += k;
    }
    out
}

/// The symbol a function is exported as, for the parts that call it.
pub(crate) fn symbol(entry: u32) -> String {
    format!("gbaa_{}", fn_name(entry))
}

/// A named function's doc comment: its name and file, and its prototype
/// if the map has one. Nothing for a function the map doesn't name.
fn fn_doc(names: &SourceMap, entry: u32) -> TokenStream {
    let Some(item) = names.functions.get(&entry) else {
        return TokenStream::new();
    };
    let head = match &item.file {
        Some(file) => format!(" {}, {file}", item.name),
        None => format!(" {}", item.name),
    };
    let proto = item.proto.as_ref().map(|p| {
        let p = format!(" `{p}`");
        quote!(#[doc = ""] #[doc = #p])
    });
    quote!(#[doc = #head] #proto)
}

/// `base`'s `names` module and `addr!`, for a named print: each named
/// datum, and each named function's key, as a `u32` constant. Empty without
/// a map.
fn names_module(names: Option<&SourceMap>) -> TokenStream {
    let Some(n) = names else {
        return TokenStream::new();
    };
    let consts = n.idents().map(|(id, _, k)| {
        let (id, v) = (quote::format_ident!("{id}"), hex(k));
        quote!(pub const #id: u32 = #v;)
    });
    quote! {
        /// The source map's data and functions, by name: addresses and keys.
        #[allow(non_upper_case_globals)]
        pub mod names {
            #(#consts)*
        }
        /// A data address by name, `addr!(gHeap)`, or an offset into one,
        /// `addr!(gHeap + 8)`, or a function's key, `addr!(TaskDummy)`:
        /// one `u32` expression.
        #[macro_export]
        macro_rules! addr {
            ($n:ident) => {
                $crate::names::$n
            };
            ($n:ident + $o:literal) => {
                ($crate::names::$n + $o)
            };
        }
    }
}

/// Write one part crate's source in `src`: its functions as `mNNN.rs`
/// modules, and a `lib.rs` declaring the functions of other parts it
/// calls. `exported`: the functions other parts call, which it exports by
/// symbol. Returns the functions whose registers stay in `Machine`, with
/// why ([`crate::lower::lower_func_checked`]).
pub fn write_part(
    files: &mut Files,
    src: &Path,
    funcs: &[(&Ctx, &Func)],
    exported: &std::collections::HashSet<u32>,
) -> std::io::Result<Vec<(u32, String)>> {
    let mut mods = Vec::new();
    let mut unchecked = Vec::new();
    for (i, chunk) in funcs.chunks(PER_MODULE).enumerate() {
        let name = quote::format_ident!("m{:03}", i);
        let fns = chunk.iter().map(|(ctx, f)| {
            let attr = exported.contains(&f.entry).then(|| {
                let s = symbol(f.entry);
                quote!(#[unsafe(export_name = #s)])
            });
            let (body, why) = lower_func_checked(ctx, f, &ctx.fn_ident(f.entry));
            unchecked.extend(why.map(|w| (f.entry, w)));
            let doc = ctx.names.map(|n| fn_doc(n, f.entry));
            quote!(#doc #attr #body)
        });
        let fns: Vec<_> = fns.collect();
        let file = quote! {
            #[allow(unused_imports)]
            use super::*;
            use crate::prelude::*;
            #(#fns)*
        };
        files.write(&src.join(format!("{name}.rs")), pretty(file))?;
        mods.push(name);
    }
    let mods = quote!(#(mod #mods; pub use #mods::*;)*);
    files.write(&src.join("lib.rs"), pretty(part_lib(funcs, mods)))?;
    Ok(unchecked)
}

/// A part crate's `lib.rs`: the prelude, the functions of other parts
/// `funcs` call (by symbol), and `mods`, the modules holding `funcs`.
fn part_lib(funcs: &[(&Ctx, &Func)], mods: TokenStream) -> TokenStream {
    let names = funcs.first().and_then(|(c, _)| c.names);
    let ident = |e: u32| names.map_or_else(|| fn_name(e), |n| n.fn_ident(e));
    let here: std::collections::HashSet<u32> = funcs.iter().map(|(_, f)| f.entry).collect();
    let outside: std::collections::BTreeSet<u32> = funcs
        .iter()
        .flat_map(|(_, f)| f.calls.iter().copied())
        .filter(|e| !here.contains(e))
        .collect();
    let decls = outside.iter().map(|&e| {
        let (f, s) = (ident(e), symbol(e));
        quote! {
            #[link_name = #s]
            pub fn #f(m: &mut M, pc: u32) -> Flow;
        }
    });
    // prettyplease can't print `safe fn` in an extern block, so each is
    // wrapped in a safe fn of the same name.
    let wraps = outside.iter().map(|&e| {
        let f = ident(e);
        quote! {
            #[inline]
            pub(crate) fn #f(m: &mut M, pc: u32) -> Flow {
                // SAFETY: the part defining this symbol exports it with this signature.
                unsafe { ext::#f(m, pc) }
            }
        }
    });
    // A named print's `addr!`.
    let addr = names.map(|_| {
        quote!(
            pub(crate) use base::addr;
        )
    });
    quote! {
        //! Generated by `gbaa-recompile`. Don't edit; rerun `just recompile`.
        #![allow(unused, clippy::all, non_snake_case)]
        /// Marks where each guest instruction starts. Expands to nothing.
        macro_rules! insn {
            ($($t:tt)*) => {};
        }
        use base::prelude;
        use prelude::*;
        #addr
        /// The functions of other parts this one calls, by symbol.
        mod ext {
            use crate::prelude::*;
            unsafe extern "Rust" {
                #(#decls)*
            }
        }
        #(#wraps)*
        #mods
    }
}

/// The code copied into IWRAM, recompiled: one copy's discovery and its
/// functions, each block numbered as an overlay ([`Func::block_overlay`]).
pub struct RamCode {
    pub copy: Overlay,
    pub code: Recompiled,
}

/// The guard ranges of the overlay block at `key` of `f`: its instruction
/// bytes and the stubs in the copy its function calls through, merged, as
/// (IWRAM address, length, ROM address).
pub fn guard_ranges(copy: &Overlay, f: &Func, key: u32) -> Vec<(u32, u32, u32)> {
    let in_copy = |a: u32| (copy.dst..copy.dst + copy.len).contains(&a);
    let mut bytes: Vec<(u32, u32)> = f
        .blocks
        .get(&key)
        .into_iter()
        .flat_map(|gb| {
            let n = if gb.block.thumb { 2 } else { 4 };
            gb.insns.iter().map(move |(a, _)| (*a, *a + n))
        })
        .chain(f.stubs.iter().map(|&k| {
            let a = k & !1;
            (a, a + if k & 1 != 0 { 2 } else { 4 })
        }))
        .filter(|&(a, b)| in_copy(a) && b <= copy.dst + copy.len)
        .collect();
    bytes.sort_unstable();
    let mut out: Vec<(u32, u32)> = Vec::new();
    for (a, b) in bytes {
        match out.last_mut() {
            Some(l) if a <= l.1 => l.1 = l.1.max(b),
            _ => out.push((a, b)),
        }
    }
    out.into_iter()
        .map(|(a, b)| (a, b - a, copy.rom_addr(a)))
        .collect()
}

/// The code the ROM copies into IWRAM, recompiled with `cfg`, each block
/// numbered as an overlay; a copy past the runtime's overlays is left out.
pub fn ram_code(rom: &[u8], disc: &Discovery, variants: u32, cfg: Config) -> Vec<RamCode> {
    // The IWRAM copies, static and seen running ([`crate::seen`]), each
    // built at its destination, with the versions of their blocks the code
    // patches them to; every version of every block an overlay, numbered
    // across all of them.
    let mut copies = overlays(rom, disc);
    let seen = crate::seen::overlays(rom, &copies, variants);
    copies.extend(seen);
    let mut ram: Vec<RamCode> = copies
        .into_iter()
        .map(|copy| {
            let o = (copy.src - analysis::program::ROM_BASE) as usize;
            let mut c = Ctx::at(copy.dst, &rom[o..o + copy.len as usize], &copy.disc);
            c.cfg = cfg;
            let code = build_all(&c);
            RamCode { copy, code }
        })
        .collect();
    crate::variants::add(rom, &mut ram, variants);
    let mut next = 0u16;
    let mut kept = Vec::new();
    for RamCode { copy, mut code } in ram {
        // The runtime guards at most MAX_OVERLAYS; a copy past that stays
        // interpreted.
        let blocks: usize = code.funcs.iter().map(Func::overlays).sum();
        if next as usize + blocks > runtime::overlay::MAX_OVERLAYS {
            eprintln!(
                "IWRAM copy at 0x{:08x}: over {} overlays, left to the interpreter",
                copy.dst,
                runtime::overlay::MAX_OVERLAYS
            );
            continue;
        }
        for f in &mut code.funcs {
            f.overlay = Some(next);
            next += f.overlays() as u16;
        }
        kept.push(RamCode { copy, code });
    }
    kept
}

/// The context each of `ram`'s copies is printed in.
pub fn ram_ctx<'a>(rom: &'a [u8], ram: &'a [RamCode], cfg: Config) -> Vec<Ctx<'a>> {
    ram.iter()
        .map(|rc| {
            let o = (rc.copy.src - analysis::program::ROM_BASE) as usize;
            let mut c = Ctx::at(
                rc.copy.dst,
                &rom[o..o + rc.copy.len as usize],
                &rc.copy.disc,
            );
            c.cfg = cfg;
            c
        })
        .collect()
}

/// Recompile `rom` into the crate at `dir`, making the transformations
/// `cfg` turns on, and naming what `names` names (`None`: addresses only).
/// The package is `gbaa-<name>`; the binary carries
/// `game` as the game's name ([`runtime::name`]). `crates` is the
/// directory holding `runtime` and `armv4t`.
#[allow(clippy::too_many_arguments)]
pub fn write_crate(
    dir: &Path,
    name: &str,
    game: &str,
    crates: &Path,
    rom: &[u8],
    disc: &Discovery,
    variants: u32,
    cfg: Config,
    names: Option<&SourceMap>,
) -> std::io::Result<Recompiled> {
    let name = &crate_name(name);
    // Only ever replace a crate this wrote: OUT could be anything.
    let ours = std::fs::read_to_string(dir.join("Cargo.toml"))
        .is_ok_and(|c| c.starts_with("# Generated by gbaa-recompile"));
    let empty = std::fs::read_dir(dir).map_or(true, |mut d| d.next().is_none());
    if !ours && !empty {
        return Err(std::io::Error::other(format!(
            "{} isn't empty and isn't a crate gbaa-recompile wrote",
            dir.display()
        )));
    }
    let mut ctx = Ctx::new(rom, disc);
    ctx.cfg = cfg;
    ctx.names = names;
    let r = build_all(&ctx);
    ctx.prove_saves(&r.funcs);
    let ram = ram_code(rom, disc, variants, cfg);
    let mut ram_ctx = ram_ctx(rom, &ram, cfg);
    for c in &mut ram_ctx {
        c.names = names;
    }
    // Marks the crate as ours before writing it, so a run that dies
    // midway leaves a crate the next run may replace. One already ours
    // keeps its Cargo.toml, which is rewritten below only if it changed.
    if !ours {
        std::fs::create_dir_all(dir)?;
        std::fs::write(dir.join("Cargo.toml"), GENERATED)?;
    }
    // Each file is written only if its bytes changed, and only the files
    // no longer generated are deleted, so cargo rebuilds just the crates
    // whose code changed.
    let mut files = Files::default();
    let mut all: Vec<(&Ctx, &Func)> = r.funcs.iter().map(|f| (&ctx, f)).collect();
    for (c, rc) in ram_ctx.iter().zip(&ram) {
        all.extend(rc.code.funcs.iter().map(|f| (c, f)));
    }
    let parts = parts(&all);
    // A function is exported if a function in another part calls it.
    let mut exported = std::collections::HashSet::new();
    let part_of: std::collections::HashMap<u32, usize> = parts
        .iter()
        .enumerate()
        .flat_map(|(i, p)| p.iter().map(move |(_, f)| (f.entry, i)))
        .collect();
    for (i, p) in parts.iter().enumerate() {
        for (_, f) in p {
            exported.extend(f.calls.iter().filter(|e| part_of.get(e) != Some(&i)));
        }
    }
    let path = |c: &str| crates.join(c).display().to_string();
    let deps = format!(
        "armv4t = {{ path = \"{}\" }}\nruntime = {{ path = \"{}\" }}\n",
        path("armv4t"),
        path("runtime"),
    );
    let mut part_deps = String::new();
    let mut part_mods = Vec::new();
    let mut unchecked = Vec::new();
    // Parsing and formatting the generated Rust dominates play emission.
    // Each part owns a separate directory and creates its token streams
    // locally. Limit simultaneous syntax trees under the recompiler's cap.
    use rayon::prelude::*;
    let write = |i: usize| {
        let mut files = Files::default();
        let src = dir.join(format!("parts/p{i:02}/src"));
        let why = write_part(&mut files, &src, &parts[i], &exported)?;
        Ok::<_, std::io::Error>((files, why))
    };
    for start in (0..parts.len()).step_by(6) {
        let results: Vec<_> = (start..(start + 6).min(parts.len()))
            .into_par_iter()
            .map(write)
            .collect();
        for result in results {
            let (written, why) = result?;
            files.0.extend(written.0);
            unchecked.extend(why);
        }
    }
    for i in 0..parts.len() {
        let pdir = dir.join(format!("parts/p{i:02}"));
        files.write(
            &pdir.join("Cargo.toml"),
            format!(
                "{GENERATED}[package]\nname = \"gbaa-{name}-p{i:02}\"\n{PACKAGE}\n[dependencies]\n{deps}\
                 base = {{ package = \"gbaa-{name}-base\", path = \"../../base\" }}\n"
            ),
        )?;
        let _ = writeln!(
            part_deps,
            "p{i:02} = {{ package = \"gbaa-{name}-p{i:02}\", path = \"parts/p{i:02}\" }}"
        );
        part_mods.push(quote::format_ident!("p{:02}", i));
    }

    let n = r.table.len();
    let entries = r.table.iter().map(|(&k, &f)| {
        let (k, f) = (hex(k), ctx.fn_ident(f));
        quote!((#k, #f))
    });
    let folded: Vec<_> = folded(&ctx, &r.funcs)
        .into_iter()
        .map(|(a, b)| {
            let (a, b) = (hex(a), hex(b));
            quote!((#a, #b))
        })
        .collect();
    let n_folded = folded.len();
    let fns: Vec<_> = fn_bytes(rom, &all)
        .into_iter()
        .map(|f| {
            let (entry, hash) = (hex(f.entry), proc_macro2::Literal::u64_unsuffixed(f.hash));
            let ranges = f.ranges.iter().map(|&(a, b)| {
                let (a, b) = (hex(a), hex(b));
                quote!((#a, #b))
            });
            let calls = f
                .calls
                .iter()
                .map(|&c| proc_macro2::Literal::u32_unsuffixed(c));
            let keys = f.keys.iter().map(|&k| hex(k));
            quote!(runtime::dispatch::FnBytes {
                entry: #entry,
                hash: #hash,
                ranges: &[#(#ranges),*],
                calls: &[#(#calls),*],
                keys: &[#(#keys),*],
            })
        })
        .collect();
    let n_fns = fns.len();
    let extent = |e: &Extent| {
        let (len, stub) = (proc_macro2::Literal::u16_unsuffixed(e.len), hex(e.stub));
        quote!(runtime::dispatch::Extent { len: #len, stub: #stub })
    };
    let extents: Vec<_> = r.extents.values().map(extent).collect();
    let n_inner = r.inner.len();
    let inner = r.inner.keys().map(|&k| hex(k));
    let inner_extents: Vec<_> = r.inner.values().map(extent).collect();
    // A RAM key's overlays are its block's versions, in the function the
    // table names.
    let mut ram_table: BTreeMap<u32, (u32, u16, u16)> = BTreeMap::new();
    let mut ram_extents: BTreeMap<u32, Extent> = BTreeMap::new();
    let mut guards = Vec::new();
    for rc in &ram {
        let funcs: BTreeMap<u32, &Func> = rc.code.funcs.iter().map(|f| (f.entry, f)).collect();
        for (&k, &f) in &rc.code.table {
            let o = funcs[&f].block_overlay(k).expect("an overlay block");
            ram_table
                .entry(k)
                .or_insert((f, o, funcs[&f].versions(k) as u16));
            ram_extents.entry(k).or_insert(rc.code.extents[&k]);
        }
        for f in &rc.code.funcs {
            for &key in f.blocks.keys() {
                let ranges = guard_ranges(&rc.copy, f, key);
                let rom_ranges = ranges.iter().map(|&(a, n, s)| {
                    let (a, n, s) = (hex(a), proc_macro2::Literal::u32_unsuffixed(n), hex(s));
                    quote!((#a, #n, #s))
                });
                guards.push(quote!(runtime::overlay::Overlay {
                    ranges: &[#(#rom_ranges),*],
                    image: None,
                }));
                // A variant's bytes are its own, the ranges' in order.
                for v in f.variants.get(&key).into_iter().flatten() {
                    let mut at = 0u32;
                    let own = ranges.iter().map(|&(a, n, _)| {
                        let (a, l, s) = (hex(a), proc_macro2::Literal::u32_unsuffixed(n), at);
                        at += n;
                        quote!((#a, #l, #s))
                    });
                    let own: Vec<_> = own.collect();
                    let bytes = proc_macro2::Literal::byte_string(&v.bytes);
                    guards.push(quote!(runtime::overlay::Overlay {
                        ranges: &[#(#own),*],
                        image: Some(#bytes),
                    }));
                }
            }
        }
    }
    let (n_ram, n_guards) = (ram_table.len(), guards.len());
    let ram_entries = ram_table.iter().map(|(&k, &(f, o, n))| {
        let (k, f) = (hex(k), ctx.fn_ident(f));
        let (o, n) = (
            proc_macro2::Literal::u16_unsuffixed(o),
            proc_macro2::Literal::u16_unsuffixed(n),
        );
        quote!((#k, #f, #o, #n))
    });
    let ram_extents: Vec<_> = ram_extents.values().map(extent).collect();
    let table = quote! {
        use crate::prelude::*;
        #(use #part_mods::*;)*
        /// The ROM's dispatch keys, sorted: every function's entry, and
        /// every block start of the functions printed in v1 form.
        pub static BLOCKS: [(u32, runtime::dispatch::GuestFn<crate::P>); #n] = [#(#entries),*];
        /// The other block starts of the structured functions, sorted.
        pub static INNER: [u32; #n_inner] = [#(#inner),*];
        /// Where each of `INNER` ticks.
        pub static INNER_EXTENTS: [runtime::dispatch::Extent; #n_inner] = [#(#inner_extents),*];
        /// Every block start of every overlay, sorted, with its first
        /// overlay and its number of versions.
        pub static RAM_BLOCKS: [(u32, runtime::dispatch::GuestFn<crate::P>, u16, u16); #n_ram] =
            [#(#ram_entries),*];
        /// Each overlay block version's guard: the IWRAM bytes it was
        /// compiled from.
        pub static OVERLAYS: [runtime::overlay::Overlay; #n_guards] = [#(#guards),*];
        /// Where each of `BLOCKS` ticks, for the block-timed interpreter.
        pub static EXTENTS: [runtime::dispatch::Extent; #n] = [#(#extents),*];
        /// The same for `RAM_BLOCKS`.
        pub static RAM_EXTENTS: [runtime::dispatch::Extent; #n_ram] = [#(#ram_extents),*];
        /// The ROM ranges const-prop folded loads from, sorted and merged.
        pub static FOLDED: [(u32, u32); #n_folded] = [#(#folded),*];
        /// Every function's ROM bytes, sorted by entry: what a changed
        /// ROM must keep for it to run compiled.
        pub static FNS: [runtime::dispatch::FnBytes; #n_fns] = [#(#fns),*];
    };
    files.write(&dir.join("src/table.rs"), pretty(table))?;

    let head = lib_head(quote!(runtime::dispatch), rom_alias());
    let timing = match cfg.clock {
        Clock::Exact => quote!(Exact),
        Clock::Static => quote!(Static),
        Clock::Instant => quote!(Instant),
        Clock::Native => quote!(Native),
    };
    let names_mod = names_module(names);
    let base = quote! {
        //! Generated by `gbaa-recompile`. Don't edit; rerun `just recompile`.
        //! What every part of the code shares: the prelude, the platform
        //! and the table, which the main crate defines.
        #![allow(unused, clippy::all, non_snake_case)]
        #head
        #names_mod
        /// The platform this build runs on. An ESP32 build changes this line.
        pub type P = desktop::Desktop;
        unsafe extern "Rust" {
            /// The recompiled ROM: the main crate's `CODE`.
            #[link_name = "gbaa_code"]
            pub static CODE: runtime::dispatch::Code<P>;
        }
    };
    files.write(&dir.join("base/src/lib.rs"), pretty(base))?;
    files.write(
        &dir.join("base/Cargo.toml"),
        format!(
            "{GENERATED}[package]\nname = \"gbaa-{name}-base\"\n{PACKAGE}\n[dependencies]\n{deps}\
             desktop = {{ path = \"{}\" }}\n",
            path("desktop")
        ),
    )?;
    let hash = proc_macro2::Literal::u64_unsuffixed(runtime::dispatch::rom_hash(rom));
    let spins = crate::spins::for_rom(rom)
        .into_iter()
        .map(proc_macro2::Literal::u32_unsuffixed);
    let lib = quote! {
        //! Generated by `gbaa-recompile`. Don't edit; rerun `just recompile`.
        //! The code is in the part crates (`parts/pNN`), at most
        //! `PART_INSNS` guest instructions each, so no one rustc holds it all.
        #![allow(unused, clippy::all, non_snake_case)]
        pub use base::{P, prelude};
        mod table;
        /// The recompiled ROM.
        #[unsafe(export_name = "gbaa_code")]
        pub static CODE: runtime::dispatch::Code<P> = runtime::dispatch::Code {
            blocks: &table::BLOCKS,
            ram_blocks: &table::RAM_BLOCKS,
            overlays: &table::OVERLAYS,
            extents: &table::EXTENTS,
            ram_extents: &table::RAM_EXTENTS,
            inner: &table::INNER,
            inner_extents: &table::INNER_EXTENTS,
            folded: &table::FOLDED,
            rom_hash: #hash,
            fns: &table::FNS,
            timing: runtime::Timing::#timing,
            // A cached crate is built in its final folder after generation.
            seeds_file: Some(concat!(env!("CARGO_MANIFEST_DIR"), "/seeds.txt")),
            spins: &[#(#spins),*],
        };
    };
    files.write(&dir.join("src/lib.rs"), pretty(lib))?;
    let krate = crate_ident(name);
    // The ROM the binary carries (MAIN's `include_bytes!`).
    files.write(&dir.join("rom.gba"), rom)?;
    let main = MAIN
        .replace("GEN", &krate)
        .replace("\"GAME\"", &format!("{game:?}"));
    files.write(&dir.join("src/main.rs"), main)?;
    let call = dir.join(format!("src/bin/call-{name}.rs"));
    files.write(&call, CALL.replace("GEN", &krate))?;

    let cargo = format!(
        r#"{GENERATED}[package]
name = "gbaa-{name}"
{PACKAGE}
# Its own workspace: not a member of gbaa's. The base and parts are members.
[workspace]

[dependencies]
{deps}desktop = {{ path = "{}" }}
base = {{ package = "gbaa-{name}-base", path = "base" }}
{part_deps}
[profile.release]
debug = false
incremental = false
"#,
        path("desktop"),
    );
    for d in ["src", "base", "parts"] {
        files.prune(&dir.join(d))?;
    }
    write_if_changed(&dir.join("Cargo.toml"), cargo)?;
    let text = report(name, disc, &r, &ram, &unchecked, cfg.locals);
    write_if_changed(&dir.join("report.txt"), text)?;
    Ok(r)
}

/// Every generated Cargo.toml's first line.
pub(crate) const GENERATED: &str =
    "# Generated by gbaa-recompile. Don't edit; rerun `just recompile`.\n";

/// Every generated package's fields after its name.
pub(crate) const PACKAGE: &str = "version = \"0.1.0\"\nedition = \"2024\"\npublish = false\n";

/// `name` as a Cargo package name: lowercase letters, digits and single
/// dashes (`Pokemon - Emerald Version` is `pokemon-emerald-version`), the
/// game's-name rule ([`runtime::name::GameName`]).
pub fn crate_name(name: &str) -> String {
    runtime::name::GameName(name).to_string()
}

fn crate_ident(name: &str) -> String {
    format!("gbaa_{name}").replace('-', "_")
}

/// `report.txt`: what was recompiled.
/// `unchecked`: the functions whose locals check failed, with why, so
/// their registers stay in `Machine`; listed if `locals` is on everywhere.
pub fn report(
    name: &str,
    disc: &Discovery,
    r: &Recompiled,
    ram: &[RamCode],
    unchecked: &[(u32, String)],
    locals: bool,
) -> String {
    let blocks: usize = r.funcs.iter().map(|f| f.blocks.len()).sum();
    let insns: usize = r
        .funcs
        .iter()
        .flat_map(|f| f.blocks.values())
        .map(|b| b.insns.len())
        .sum();
    let mut s = String::new();
    let _ = writeln!(s, "gbaa-recompile: {name}");
    let _ = writeln!(
        s,
        "functions {} (entries {}), blocks {blocks}, dispatch keys {}, instructions {insns}",
        r.funcs.len(),
        disc.entries.len(),
        r.table.len()
    );
    // Step 8 of docs/structured-codegen-design.md: the functions printed
    // structured, and why the rest stay v1.
    let mut why: BTreeMap<V1, usize> = BTreeMap::new();
    for w in r.v1.values() {
        *why.entry(*w).or_default() += 1;
    }
    let why: Vec<String> = why.iter().map(|(w, n)| format!("{w:?} {n}")).collect();
    let _ = writeln!(
        s,
        "structured functions {} of {}, inner block starts {}; v1: {}",
        r.funcs.len() - r.v1.len(),
        r.funcs.len(),
        r.inner.len(),
        if why.is_empty() {
            "none".into()
        } else {
            why.join(", ")
        }
    );
    for (e, w) in r.v1.iter().filter(|(_, w)| **w != V1::Off).take(50) {
        let _ = writeln!(s, "  v1 0x{e:08x}: {w:?}");
    }
    // Step 9: registers in locals, but where the write-back check failed.
    if locals {
        let _ = writeln!(
            s,
            "registers in locals: {} of {} functions",
            r.funcs.len() - unchecked.len(),
            r.funcs.len()
        );
        for (e, w) in unchecked.iter().take(50) {
            let _ = writeln!(s, "  in Machine 0x{e:08x}: {w}");
        }
    }
    let _ = writeln!(
        s,
        "discovered instructions {}, not in any block {}",
        disc.code.len(),
        r.uncovered.len()
    );
    for (a, t) in r.uncovered.iter().take(50) {
        let _ = writeln!(
            s,
            "  uncovered {a:#010x} {}",
            if *t { "thumb" } else { "arm" }
        );
    }
    let unresolved = disc.rec.jumps.len() - disc.rec.resolved().count();
    let _ = writeln!(
        s,
        "indirect jumps {}, unresolved {unresolved}",
        disc.rec.jumps.len()
    );
    // Flag liveness's effect (decision 9): the flag writes kept, and the
    // exits whose yield path writes the ones it deleted (step 2 of
    // docs/structured-codegen-design.md).
    let (mut kept, mut yields, mut exits) = (0, 0, 0);
    for b in r.funcs.iter().flat_map(|f| f.blocks.values()) {
        let insts = &b.block.insts;
        for (i, inst) in insts.iter().enumerate() {
            match inst.op {
                Op::SetFlag(..) => kept += 1,
                Op::YieldFlag(..) => {
                    yields += 1;
                    exits += !matches!(insts[i + 1].op, Op::YieldFlag(..)) as usize;
                }
                _ => {}
            }
        }
    }
    let _ = writeln!(
        s,
        "flag writes {kept}; exits whose yield path writes flags {exits} ({yields} flags)"
    );
    let n: usize = ram
        .iter()
        .flat_map(|rc| &rc.code.funcs)
        .map(Func::overlays)
        .sum();
    let _ = writeln!(
        s,
        "overlays {n} (blocks of code copied into IWRAM, decision 7)"
    );
    for rc in ram {
        let c = &rc.copy;
        let _ = writeln!(
            s,
            "  IWRAM copy 0x{:08x}..0x{:08x} from ROM 0x{:08x}: functions {}, blocks {}, \
             discovered instructions {}, not in any block {}",
            c.dst,
            c.dst + c.len,
            c.src,
            rc.code.funcs.len(),
            rc.code.table.len(),
            c.disc.code.len(),
            rc.code.uncovered.len()
        );
        for f in &rc.code.funcs {
            let bytes: u32 = f
                .blocks
                .keys()
                .flat_map(|&k| guard_ranges(c, f, k))
                .map(|r| r.1)
                .sum();
            let first = f.overlay.unwrap();
            let _ = writeln!(
                s,
                "  overlays {first}..{}: 0x{:08x} from ROM 0x{:08x}, {bytes} bytes of code in {} blocks",
                first as usize + f.overlays(),
                f.entry,
                c.rom_addr(f.entry & !1),
                f.blocks.len()
            );
            for (k, vs) in &f.variants {
                let _ = writeln!(s, "    block 0x{k:08x}: {} patched versions", vs.len());
            }
        }
    }
    s
}

/// The generated `main`: the desktop front end with this ROM's code, and
/// the ROM itself, which it runs when given none, under the game's name
/// (`GAME`, the key its saves are filed under).
const MAIN: &str = r#"//! Generated by gbaa-recompile: `gbaa-desktop`'s command line, running
//! the recompiled code (or only the interpreter, with `--interp`) on the
//! ROM it was recompiled from, `rom.gba`, built in, named "GAME"; a ROM
//! given runs instead.

fn main() -> std::process::ExitCode {
    desktop::main(
        Some(&GEN::CODE),
        Some(desktop::Embedded {
            rom: include_bytes!("../rom.gba"),
            name: "GAME",
        }),
    )
}
"#;

/// `call-<name>`: run one guest function, recompiled or interpreted, and print the
/// CPU state it returns with. For checking code that a ROM never runs on
/// its own (the LLVM jump-table sample).
const CALL: &str = r#"//! Generated by gbaa-recompile.
//!
//! call-NAME ROM KEY R0 [--interp] [--frames N]: call the guest function at KEY
//! (bit 0 set for Thumb) with r0 = R0 and lr pointing at IWRAM, stop when
//! it returns there, and print the CPU state. A ROM other than the one
//! recompiled runs with the functions its bytes made stale interpreted
//! (`runtime::dispatch::stale`), and says how many.

use runtime::dispatch::{self, Stats};
use runtime::Machine;

fn num(s: &str) -> u64 {
    let s = s.replace('_', "");
    match s.strip_prefix("0x") {
        Some(h) => u64::from_str_radix(h, 16),
        None => s.parse(),
    }
    .unwrap_or_else(|_| panic!("not a number: {s}"))
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [rom_path, key, r0, ..] = args.as_slice() else {
        panic!("usage: call ROM KEY R0 [--interp] [--frames N]");
    };
    let rom: &'static [u8] = std::fs::read(rom_path).expect("ROM").leak();
    let code = &GEN::CODE;
    let mut stale = vec![false; code.fns.len()];
    let mut keys: Vec<u32> = Vec::new();
    if dispatch::rom_hash(rom) != code.rom_hash {
        assert!(!code.fns.is_empty(), "not the ROM this was recompiled from");
        let n = code.mark_stale(rom, &mut stale);
        keys = code.stale_keys(&stale).collect();
        keys.sort_unstable();
        keys.dedup();
        println!("stale {} changed {} callers {}", n.total(), n.changed, n.callers);
    }
    let interp = args.iter().any(|a| a == "--interp");
    let frames = args
        .iter()
        .position(|a| a == "--frames")
        .map_or(10, |i| num(&args[i + 1]));
    let key = num(key) as u32;
    let mut m = Box::new(Machine::new(rom, desktop::Desktop::headless()));
    m.set_timing(code.timing);
    m.spin_list = code.spins;
    m.bus.stale = keys.leak();
    m.cpu.r[0] = num(r0) as u32;
    m.cpu.r[14] = 0x0300_0000;
    let t = if key & 1 != 0 { armv4t::interp::T_BIT } else { 0 };
    m.cpu.cpsr = (m.cpu.cpsr & !armv4t::interp::T_BIT) | t;
    m.cpu.pc = key & !1;
    let mut stats = Stats::default();
    let code = (!interp).then_some(code);
    let mut why = dispatch::Stop::FrameEnd;
    for _ in 0..frames {
        why = dispatch::run(&mut m, code, Some(0x0300_0000), &mut stats);
        if why != dispatch::Stop::FrameEnd {
            break;
        }
    }
    let c = &m.cpu;
    println!("stop {why:x?} pc {:08x} cpsr {:08x}", c.pc, c.cpsr);
    for (i, r) in c.r.iter().enumerate() {
        print!("r{i}={r:08x}{}", if i % 5 == 4 { "\n" } else { " " });
    }
    println!("calls {} interpreted {}", stats.calls, stats.interpreted);
}
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seeds_follow_the_built_crate_out_of_staging() {
        let dir = std::env::temp_dir().join(format!("gbaa-stage-{}", std::process::id()));
        let base = analysis::program::ROM_BASE;
        let rom = 0xeaff_fffe_u32.to_le_bytes(); // b .
        let disc = analysis::discovery::discover_at(base, rom.to_vec(), &[base]);
        write_crate(
            &dir,
            "play",
            "test",
            Path::new("crates"),
            &rom,
            &disc,
            0,
            Config::default(),
            None,
        )
        .unwrap();
        let text = std::fs::read_to_string(dir.join("src/lib.rs")).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(text.contains("CARGO_MANIFEST_DIR") && text.contains("/seeds.txt"));
        assert!(!text.contains(&dir.display().to_string()));
    }

    /// `--names`: the definition, the table, the key and the address
    /// constants all use the map's name; with no map, none does.
    #[test]
    fn a_source_map_names_the_play_crate_throughout() {
        let base = analysis::program::ROM_BASE;
        let rom = 0xeaff_fffe_u32.to_le_bytes(); // b .
        let disc = analysis::discovery::discover_at(base, rom.to_vec(), &[base]);
        let sha = crate::names::sha1_hex(&rom);
        let map = format!(
            "[map]\nrom_sha1 = \"{sha}\"\n[functions]\n0x08000000 = {{ name = \"Spin\" }}\n\
             [data]\n0x02000000 = {{ name = \"gBuf\", size = 4 }}\n"
        );
        let map = SourceMap::from_texts(&sha, &[&map]).unwrap();
        let print = |names: Option<&SourceMap>| {
            let tag = if names.is_some() { "named" } else { "plain" };
            let dir = std::env::temp_dir().join(format!("gbaa-{tag}-{}", std::process::id()));
            let (crates, cfg) = (Path::new("crates"), Config::default());
            write_crate(&dir, "play", "test", crates, &rom, &disc, 0, cfg, names).unwrap();
            let files = [
                "parts/p00/src/m000.rs",
                "parts/p00/src/lib.rs",
                "src/table.rs",
                "base/src/lib.rs",
            ];
            let text = files.map(|f| std::fs::read_to_string(dir.join(f)).unwrap());
            std::fs::remove_dir_all(&dir).unwrap();
            text
        };
        let [part, lib, table, shared] = print(Some(&map));
        assert!(part.contains("pub fn Spin("), "{part}");
        assert!(lib.contains("use base::addr;"), "{lib}");
        assert!(table.contains("(0x0800_0000, Spin)"), "{table}");
        assert!(shared.contains("macro_rules! addr"), "{shared}");
        assert!(
            shared.contains("pub const gBuf: u32 = 0x0200_0000;"),
            "{shared}"
        );
        for text in print(None) {
            assert!(!text.contains("Spin") && !text.contains("addr!"), "{text}");
            assert!(
                !text.contains("gBuf") && !text.contains("base::addr"),
                "{text}"
            );
        }
    }

    #[test]
    fn files_keep_unchanged_mtimes_and_prune_the_rest() {
        let dir = std::env::temp_dir().join(format!("gbaa-files-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (a, b) = (dir.join("src/a.rs"), dir.join("src/old/b.rs"));
        let mut files = Files::default();
        files.write(&a, "a").unwrap();
        files.write(&b, "b").unwrap();
        let t = std::fs::metadata(&a).unwrap().modified().unwrap();
        // A second run writes `a` with the same bytes and no longer `b`.
        let mut files = Files::default();
        files.write(&a, "a").unwrap();
        files.prune(&dir.join("src")).unwrap();
        assert_eq!(std::fs::metadata(&a).unwrap().modified().unwrap(), t);
        assert!(!dir.join("src/old").exists());
        files.write(&a, "a2").unwrap();
        assert_eq!(std::fs::read_to_string(&a).unwrap(), "a2");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
