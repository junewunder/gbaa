//! A whole game as one Rust crate: what every printed function names,
//! declared, so that the compiler reads the print as we mean it.
//!
//! ```text
//! src/lib.rs        what every file here starts from
//! src/types.rs      structs and unions, their sizes asserted
//! src/globals.rs    what is at a fixed address, as `Place`s
//! src/values.rs     numbers with names
//! src/functions.rs  every function's address, for `func!`
//! src/externs.rs    what is called and isn't here, and why it isn't
//! src/code/*.rs     the functions
//! ```
//!
//! A function goes in the module a fact names, else in its source file's,
//! else with its neighbours in the ROM.

use crate::facts::Thing;
use crate::game::Game;
use crate::print;
use crate::shape::walk_all;
use crate::tree::{Callee, K, Maker, Place, Prog, Root, S, T};
use codegen::types::{Layout, Ty};
use rayon::prelude::*;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;
use std::path::Path;

/// The files of a crate, by their paths in it.
#[derive(Debug, Default)]
pub struct Crate {
    pub files: BTreeMap<String, String>,
    /// How many functions it has.
    pub functions: usize,
    /// The functions it calls and hasn't, and why not.
    pub missing: BTreeMap<String, String>,
}

/// Lines in a module, about: what the compiler takes in one piece.
const LINES: usize = 4000;
/// Bytes of ROM that go in one module, where nobody says which.
const NEAR: u32 = 0x4000;

/// Words every file has from `guest`, or from here. A glob's name gives
/// way to them in silence, so nothing of a game's may have one.
const OURS: [&str; 15] = [
    "Arr",
    "Part",
    "Place",
    "Ptr",
    "at",
    "bios",
    "bits",
    "call",
    "code",
    "func",
    "functions",
    "game",
    "mul_hi",
    "uninit",
    "with_bits",
];

const LIB: &str = "\
//! A game as the lifter prints it (crates/lifter/src/whole.rs): generated.
#![no_std]
#![allow(
    const_item_mutation,
    dead_code,
    non_camel_case_types,
    non_snake_case,
    non_upper_case_globals,
    unreachable_code,
    unused,
    clippy::all
)]

pub mod code;
pub mod externs;
pub mod functions;
pub mod globals;
pub mod types;
pub mod values;

mod game {
    pub use crate::{code::*, externs::*, functions, globals::*, types::*, values::*};
    pub use guest::{Addr as _, Arr, At as _, Part, Place, Ptr};
    pub use guest::{at, bios, bits, call, func, mul_hi, uninit, with_bits};
}
";

/// What the functions of a game name.
#[derive(Default)]
struct Named {
    globals: BTreeSet<u32>,
    calls: BTreeSet<u32>,
}

impl Named {
    fn of(p: &Prog) -> Named {
        let mut n = Named::default();
        let mut root = |p: &Place| {
            if let Root::Global(a) = p.root {
                n.globals.insert(a);
            }
        };
        stores(&p.body, &mut root);
        walk_all(&p.body, &mut |x| match &x.k {
            K::Read(p) | K::Addr(p) => root(p),
            K::Call(Callee::Fn(k), _) => {
                n.calls.insert(*k);
            }
            _ => {}
        });
        n
    }
}

fn stores(s: &[S], f: &mut dyn FnMut(&Place)) {
    for s in s {
        match s {
            S::Store(p, _) => f(p),
            S::If(_, a, b) => {
                stores(a, f);
                stores(b, f);
            }
            S::Loop(_, a) | S::While(_, _, a) | S::For(.., a) | S::Block(_, a) => stores(a, f),
            S::Match(_, c, d) => {
                c.iter().for_each(|c| stores(&c.1, f));
                stores(d, f);
            }
            _ => {}
        }
    }
}

/// The functions `ks` of `g` as a crate on the one at `guest`.
pub fn whole(g: &Game, ks: &[u32], guest: &Path) -> Result<Crate, String> {
    let one = |&k: &u32| -> (u32, Result<(String, Named), String>) {
        let l = crate::lift::lift(g, k);
        (
            k,
            l.map(|l| (crate::lift::text(g, &l).text, Named::of(&l.tree))),
        )
    };
    let all: BTreeMap<u32, _> = ks.par_iter().map(one).collect();
    let mut c = Crate::default();
    let mut named = Named::default();
    let mut code: BTreeMap<String, Vec<&str>> = BTreeMap::new();
    for (&k, f) in &all {
        let Ok((text, n)) = f else { continue };
        c.functions += 1;
        named.globals.extend(&n.globals);
        named.calls.extend(&n.calls);
        code.entry(module(g, k)).or_default().push(text);
    }
    let guest = guest.display();
    c.put(
        "Cargo.toml",
        format!(
            "[package]\nname = \"game\"\nversion = \"0.0.0\"\nedition = \"2024\"\npublish = false\n\n\
             [dependencies]\nguest = {{ path = {:?} }}\n\n[workspace]\n\n\
             # Arithmetic wraps, and an address may be at any byte.\n\
             [profile.dev]\noverflow-checks = false\ndebug-assertions = false\n",
            guest.to_string()
        ),
    );
    c.put("src/lib.rs", LIB.into());
    c.code(code);
    c.put("src/types.rs", types(g));
    c.put("src/globals.rs", globals(g, &named.globals)?);
    c.put("src/values.rs", values(g));
    let at = |k: &u32| {
        let n = print::func_name(g, *k);
        format!("pub mod {n} {{\n    pub const AT: u32 = {k:#010x};\n}}\n")
    };
    c.put("src/functions.rs", g.sigs.keys().map(at).collect());
    let mut out = String::from(
        "use crate::game::*;\n\nunsafe extern \"Rust\" {\n    \
         /// The function at an address, whoever has it.\n    \
         pub safe fn call(f: u32, args: &[u32]) -> u32;\n    \
         /// The BIOS function of a number.\n    \
         pub safe fn bios(n: u8, args: &[u32]) -> u32;\n",
    );
    for &k in &named.calls {
        let why = match all.get(&k) {
            Some(Ok(_)) => continue,
            Some(Err(e)) => e,
            None => "not asked for",
        };
        let _ = writeln!(out, "    /// {why}\n    {}", declared(g, k));
        c.missing.insert(print::func_name(g, k), why.into());
    }
    c.put("src/externs.rs", out + "}\n");
    let ours = taken(g, &named);
    match &ours[..] {
        [] => Ok(c),
        _ => Err(format!(
            "these names are the print's own words: {}",
            ours.join(", ")
        )),
    }
}

/// The game's names that are words of the print too.
fn taken(g: &Game, named: &Named) -> Vec<String> {
    let globals = named.globals.iter().map(|&a| print::global_name(g, a));
    let all = (g.sigs.keys().map(|&k| print::func_name(g, k)))
        .chain(globals)
        .chain(g.map.types.keys().map(|t| print::struct_name(g, t)))
        .chain(g.consts.all(g).into_keys());
    all.filter(|n| OURS.contains(&n.as_str())).collect()
}

impl Crate {
    fn put(&mut self, path: &str, text: String) {
        self.files.insert(path.into(), text);
    }

    /// Modules of a size, each in the order of the ROM.
    fn code(&mut self, all: BTreeMap<String, Vec<&str>>) {
        let mut files: BTreeMap<String, String> = BTreeMap::new();
        for (name, fs) in all {
            let (mut n, mut lines) = (1, 0);
            for f in fs {
                let have = f.lines().count();
                if lines > 0 && lines + have > LINES {
                    (n, lines) = (n + 1, 0);
                }
                lines += have + 1;
                let mut name = name.clone();
                if n > 1 {
                    let _ = write!(name, "_part{n}");
                }
                let file = files.entry(name).or_insert("use crate::game::*;\n".into());
                let _ = write!(file, "\n{f}");
            }
        }
        let list = |n: &String| format!("mod {n};\npub use {n}::*;\n");
        self.put("src/code/mod.rs", files.keys().map(list).collect());
        for (n, t) in files {
            self.put(&format!("src/code/{n}.rs"), t);
        }
    }

    /// Writes it in the folder `to`, in place of what was there of it.
    pub fn write(&self, to: &Path) -> Result<(), String> {
        let code = to.join("src/code");
        let err = |p: &Path, e: std::io::Error| format!("{}: {e}", p.display());
        if code.exists() {
            std::fs::remove_dir_all(&code).map_err(|e| err(&code, e))?;
        }
        std::fs::create_dir_all(&code).map_err(|e| err(&code, e))?;
        for (p, t) in &self.files {
            let p = to.join(p);
            std::fs::write(&p, t).map_err(|e| err(&p, e))?;
        }
        Ok(())
    }
}

/// The module a function goes in.
fn module(g: &Game, k: u32) -> String {
    let said = g.facts.name(&Thing::Module(k & !1));
    let item = g.map.functions.get(&k);
    let file = said.or_else(|| item.and_then(|i| i.src.as_deref().or(i.file.as_deref())));
    let Some(f) = file else {
        return format!("rom_{:08x}", k / NEAR * NEAR);
    };
    let f = f.rsplit('/').next().unwrap_or(f);
    let f = f.rsplit_once('.').map_or(f, |f| f.0);
    let word = |c: char| if c.is_ascii_alphanumeric() { c } else { '_' };
    // In front, so that no file's name is a keyword or starts with a digit.
    format!("m_{}", f.chars().map(word).collect::<String>())
}

/// A function that isn't here, as its callers call it.
fn declared(g: &Game, k: u32) -> String {
    let sig = g.sigs.get(&k);
    let n = sig.map_or(0, |s| s.params.len());
    let t = |t: T| print::spell_t(g, &t);
    let ps: Vec<String> = (0..n)
        .map(|i| format!("a{i}: {}", t(Maker::param_of(g, k, i))))
        .collect();
    let ret = match sig.is_some_and(|s| s.ret > 0) {
        true => format!(" -> {}", t(Maker::ret_of(g, k))),
        false => String::new(),
    };
    let name = print::func_name(g, k);
    format!("pub safe fn {name}({}){ret};", ps.join(", "))
}

fn globals(g: &Game, at: &BTreeSet<u32>) -> Result<String, String> {
    let mut out = String::from("use crate::game::*;\n\n");
    for &a in at {
        let (_, t) = (g.datum(a).filter(|d| d.0 == a)).ok_or(format!("no type at {a:#x}"))?;
        let (n, t) = (print::global_name(g, a), print::spell(g, &t));
        let _ = writeln!(out, "pub const {n}: Place<{t}> = Place::at({a:#010x});");
    }
    Ok(out)
}

fn values(g: &Game) -> String {
    let one = |(n, (t, c)): (String, (T, u32))| {
        let c = match t.signed() {
            true => format!("{}", c as i32),
            false => format!("{c:#x}"),
        };
        format!("pub const {n}: {} = {c};\n", print::spell_t(g, &t))
    };
    g.consts.all(g).into_iter().map(one).collect()
}

// ---- structs and unions ----

fn types(g: &Game) -> String {
    let mut out = String::from("use crate::game::*;\n");
    for (n, d) in &g.map.types {
        if d.kind == "enum" || d.size == 0 || g.map.typed.marker(n).is_none() {
            continue;
        }
        let name = print::struct_name(g, n);
        let body = match apart(g, n) {
            Some(l) => fields(g, n, &name, l),
            None => shared(g, n, &name, d.size),
        };
        let _ = write!(
            out,
            "\n/// `{n}`\n#[repr(C)]\n#[derive(Clone, Copy)]\n{body}\
             const _: () = assert!(size_of::<{name}>() == {:#x});\n",
            d.size
        );
    }
    out
}

/// The bytes Rust puts a `t` at a multiple of.
fn align(g: &Game, t: &Ty) -> u32 {
    let most = |ts: &mut dyn Iterator<Item = &Ty>| ts.map(|t| align(g, t)).max().unwrap_or(1);
    match t {
        Ty::U8 | Ty::I8 | Ty::Bytes(_) => 1,
        Ty::U16 | Ty::I16 => 2,
        Ty::U32 | Ty::I32 | Ty::Ptr(_) => 4,
        Ty::Array(t, _) => align(g, t),
        Ty::Named(n) => match apart(g, n) {
            Some(l) => most(&mut l.fields.iter().map(|f| &f.2)),
            None => {
                let (size, fields) = g.map.typed.fields_of(n).unwrap_or_default();
                let all = most(&mut fields.iter().map(|f| f.2));
                if size.is_multiple_of(all) { all } else { 1 }
            }
        },
    }
}

/// The layout of a struct whose fields share no bytes and are where Rust
/// can have them.
fn apart<'a>(g: &'a Game, n: &str) -> Option<Layout<'a>> {
    let l = g.map.typed.layout(n)?;
    let fits = |f: &(String, u32, Ty)| {
        let a = align(g, &f.2);
        f.1.is_multiple_of(a) && l.size.is_multiple_of(a)
    };
    l.fields.iter().all(fits).then_some(l)
}

fn fields(g: &Game, n: &str, name: &str, l: Layout) -> String {
    let mut out = format!("pub struct {name} {{\n");
    let mut at = 0;
    let pad = |from: u32, to: u32| match to - from {
        0 => String::new(),
        n => format!("    _{from:x}: [u8; {n:#x}],\n"),
    };
    for (f, o, t) in &l.fields {
        let t = g.field(n, *o, t);
        out += &pad(at, *o);
        let _ = writeln!(out, "    pub {f}: {},", print::spell(g, &t));
        at = o + g.size(&t);
    }
    out += &pad(at, l.size);
    out += "}\n";
    if l.bits.is_empty() {
        return out;
    }
    let _ = writeln!(out, "impl {name} {{");
    for b in &l.bits {
        let unit = l.fields.iter().find(|f| f.0 == b.storage);
        let unit = &unit.expect("a bitfield is in a unit").2;
        let (f, s, lo, n) = (b.ident, &b.storage, b.lo, b.n);
        let t = match n {
            1 => "bool",
            2..=8 => "u8",
            9..=16 => "u16",
            _ => "u32",
        };
        let got = match n {
            1 => format!("bits(self.{s}, {lo}, 1) != 0"),
            _ => format!("bits(self.{s}, {lo}, {n}) as {t}"),
        };
        let _ = write!(
            out,
            "    pub fn {f}(&self) -> {t} {{\n        {got}\n    }}\n    \
             pub fn set_{f}(&mut self, to: impl guest::Bits) {{\n        \
             self.{s} = with_bits(self.{s}, {lo}, {n}, to) as {};\n    }}\n",
            print::spell(g, unit)
        );
    }
    out + "}\n"
}

/// A union, or a struct whose fields share bytes.
fn shared(g: &Game, n: &str, name: &str, size: u32) -> String {
    let (w, t) = match align(g, &Ty::Named(n.into())) {
        4 => (4, "u32"),
        2 => (2, "u16"),
        _ => (1, "u8"),
    };
    let mut out = format!("pub struct {name} {{\n");
    for (f, o, t, bits) in g.map.typed.fields_of(n).map(|f| f.1).unwrap_or_default() {
        if !bits {
            let t = print::spell(g, &g.field(n, o, t));
            let _ = writeln!(out, "    pub {f}: Part<{t}, {o:#x}>,");
        }
    }
    let _ = write!(out, "    _all: [{t}; {:#x}],\n}}\n", size / w);
    out
}

/// Whether a struct's fields are `Part`s of it: a union's are.
pub fn in_parts(g: &Game, n: &str) -> bool {
    apart(g, n).is_none()
}
