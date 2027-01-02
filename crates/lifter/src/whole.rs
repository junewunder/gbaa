//! A whole game as one Rust crate: what every printed function names,
//! declared, so that the compiler reads the print as we mean it.
//!
//! ```text
//! src/lib.rs        what every file here starts from
//! src/types.rs      structs and unions, their sizes asserted
//! src/globals.rs    what is at a fixed address: globals, tables, registers
//! src/values.rs     numbers with names
//! src/functions.rs  every function's address, for `func!`
//! src/game.rs       the console
//! src/externs.rs    what is called and isn't here, and why it isn't
//! src/code/*.rs     the functions
//! ```
//!
//! A function goes in the module a fact names, else in its source file's,
//! else with its neighbours in the ROM.

use crate::facts::{Spot, Thing};
use crate::game::Game;
use crate::odd::plain;
use crate::print;
use crate::reach::{hand, hands, may_stop, rom};
use crate::shape::{stores, walk_all};
use crate::tree::{Callee, K, Maker, Place, Prog, Root, T};
use crate::value::At;
use codegen::io_regs;
use codegen::types::{Layout, Ty};
use rayon::prelude::*;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;
use std::path::Path;

/// The files of a crate, by their paths in it.
#[derive(Debug, Default)]
pub struct Crate {
    pub files: BTreeMap<String, String>,
    /// The functions it calls and hasn't, and why not.
    pub missing: BTreeMap<u32, String>,
    /// Those it was to have and hasn't, called or not.
    pub failed: BTreeMap<u32, String>,
    /// Those it has, and what each calls.
    pub calls: BTreeMap<u32, BTreeSet<u32>>,
}

/// Lines in a module, about: what the compiler takes in one piece.
const LINES: usize = 4000;
/// Bytes of ROM that go in one module, where nobody says which.
const NEAR: u32 = 0x4000;

/// Words every file has from `guest`, or from here. A glob's name gives
/// way to them in silence, so nothing of a game's may have one.
const OURS: [&str; 32] = [
    "Arr",
    "Exit",
    "Data",
    "Game",
    "Part",
    "Ptr",
    "Reg",
    "at",
    "bios",
    "bios_left",
    "bits",
    "call",
    "call_with",
    "code",
    "cpsr",
    "div",
    "func",
    "functions",
    "game",
    "long_bios",
    "long_bios_left",
    "mul_hi",
    "rem",
    "set_cpsr",
    "set_spsr",
    "shl",
    "shr",
    "spsr",
    "stack",
    "uninit",
    "unpassed",
    "with_bits",
];

const LIB: &str = "\
//! A game as the lifter prints it (crates/lifter/src/whole.rs): generated.
#![no_std]
#![allow(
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
pub mod game;
pub mod globals;
pub mod types;
pub mod values;
";

const GAME: &str = "\
//! What every file here starts from.

pub use crate::{code::*, externs::*, functions, globals::*, types::*, values::*};
pub use guest::{Arr, At as _, Data, Exit, Game, Part, Ptr, stack};
pub use guest::{at, bits, div, func, mul_hi, ptr, rem, shl, shr, uninit, with_bits};
pub use guest::{Reg, bios, bios_left, call, call_with, cpsr, long_bios, long_bios_left, set_cpsr, set_spsr, spsr, unpassed};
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
            K::Call(Callee::Fn(k), ..) => {
                n.calls.insert(*k);
            }
            _ => {}
        });
        n
    }
}

/// The functions `ks` of `g` as a crate on the one at `guest`. What they call
/// and isn't there is handed the console: whoever has it needs one. Those
/// written by hand are called by their address, printed or not.
pub fn whole(g: &mut Game, ks: &[u32], guest: &Path) -> Result<Crate, String> {
    let ks = ks.iter().copied();
    let has: BTreeSet<u32> = ks.filter(|&k| !g.is_by_hand(k)).collect();
    let others: Vec<u32> = g.quiet.difference(&has).copied().collect();
    hand(g, &others);
    let g = &*g;
    let one = |&k: &u32| -> (u32, Result<(String, Named), String>) {
        let l = crate::lift::lift(g, k);
        (
            k,
            l.map(|l| (crate::lift::text(g, &l).text, Named::of(&l.tree))),
        )
    };
    let all: BTreeMap<u32, _> = has.par_iter().map(one).collect();
    let mut c = Crate::default();
    let mut named = Named::default();
    let mut code: BTreeMap<String, Vec<&str>> = BTreeMap::new();
    for (&k, f) in &all {
        let (text, n) = match f {
            Ok(f) => f,
            Err(why) => {
                c.failed.insert(k, why.clone());
                continue;
            }
        };
        c.calls.insert(k, n.calls.clone());
        named.globals.extend(&n.globals);
        named.calls.extend(&n.calls);
        code.entry(module(g, k)).or_default().push(text);
    }
    let guest = guest.display();
    c.put(
        "Cargo.toml",
        format!(
            "[package]\nname = \"game\"\nversion = \"0.0.0\"\nedition = \"2024\"\npublish = false\n\n\
             [dependencies]\nguest = {{ path = {:?} }}\n\n\
             [features]\nfill = [\"guest/fill\"]\n\n[workspace]\n\n\
             # Arithmetic wraps, and an address may be at any byte.\n\
             [profile.dev]\noverflow-checks = false\ndebug-assertions = false\n",
            guest.to_string()
        ),
    );
    c.put("src/lib.rs", LIB.into());
    c.put("src/game.rs", GAME.into());
    c.code(code);
    c.put("src/types.rs", types(g));
    c.put("src/globals.rs", globals(g, &named.globals)?);
    c.put("src/values.rs", values(g));
    let at = |k: &u32| {
        let n = print::func_name(g, *k);
        format!("pub mod {n} {{\n    pub const AT: u32 = {k:#010x};\n}}\n")
    };
    c.put("src/functions.rs", g.sigs.keys().map(at).collect());
    let mut out = String::from("use crate::game::*;\n");
    for &k in &named.calls {
        let why = match all.get(&k) {
            Some(Ok(_)) => continue,
            Some(Err(e)) => e,
            None if g.is_by_hand(k) => "written by hand",
            None => "not asked for",
        };
        let _ = write!(out, "\n/// {why}\n{}", elsewhere(g, k));
        if !g.is_by_hand(k) {
            c.missing.insert(k, why.into());
        }
    }
    c.put("src/externs.rs", out);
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
}

/// Writes a crate's files in the folder `to`, in place of what was there of
/// it. What is the same stays as it is, and is not compiled again.
pub fn write(files: &BTreeMap<String, String>, to: &Path) -> Result<(), String> {
    let err = |p: &Path, e: std::io::Error| format!("{}: {e}", p.display());
    let code: BTreeSet<&Path> = (files.keys())
        .filter_map(|p| Path::new(p).parent())
        .filter(|p| p.ends_with("src/code"))
        .collect();
    for dir in code {
        let Ok(old) = std::fs::read_dir(to.join(dir)) else {
            continue;
        };
        for old in old.flatten() {
            let here = dir.join(old.file_name());
            if !here.to_str().is_some_and(|p| files.contains_key(p)) {
                std::fs::remove_file(old.path()).map_err(|e| err(&old.path(), e))?;
            }
        }
    }
    for (p, t) in files {
        put(&to.join(p), t.as_bytes())?;
    }
    Ok(())
}

/// Writes a file, unless it has just that.
pub fn put(p: &Path, text: &[u8]) -> Result<(), String> {
    let err = |p: &Path, e: std::io::Error| format!("{}: {e}", p.display());
    if std::fs::read(p).is_ok_and(|was| was == text) {
        return Ok(());
    }
    let dir = p.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir).map_err(|e| err(dir, e))?;
    std::fs::write(p, text).map_err(|e| err(p, e))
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

/// A function that isn't here, as its callers call it: whoever links this
/// has it.
fn elsewhere(g: &Game, k: u32) -> String {
    let f = Face::of(g, k);
    let names = (0..f.takes.len()).map(|i| format!("a{i}"));
    let mut ps: Vec<String> = names.zip(&f.takes).map(|(a, t)| a + ": " + t).collect();
    ps.push("g: &mut Game".into());
    let words: Vec<String> = (f.takes.iter().enumerate())
        .map(|(i, t)| word(t, &format!("a{i}")))
        .collect();
    let name = print::func_name(g, k);
    let sig = g.sigs.get(&k);
    let one = sig.is_none_or(|s| plain(s) && s.gives.len() < 2);
    let (call, back) = if one {
        let call = format!("call({k:#010x}, &[{}], g)", words.join(", "));
        (call, f.gives.as_ref().map(|t| of_word(t, "r")))
    } else {
        // Only one written by hand is such and here, and none of those takes
        // more than registers.
        let passed: Option<Vec<String>> = (f.from.iter().zip(&words))
            .map(|(at, x)| Some(format!("({}, {x})", reg(*at)?)))
            .collect();
        let wanted: Option<Vec<String>> = f.to.iter().map(|at| reg(*at)).collect();
        let call = match (passed, wanted) {
            (Some(p), Some(w)) => {
                format!(
                    "call_with({k:#010x}, [{}], [{}], g)",
                    p.join(", "),
                    w.join(", ")
                )
            }
            _ => format!("panic!(\"{name} isn't here, and takes words on the stack\")"),
        };
        (call, f.gives.as_ref().map(|t| of_words(t, "r")))
    };
    let (ret, call, back) = match (&f.gives, f.stops) {
        (Some(t), true) => (
            format!(" -> Result<{t}, Exit>"),
            format!("let r = {call}?;"),
            format!("Ok({})", back.unwrap()),
        ),
        (None, true) => (
            " -> Result<(), Exit>".into(),
            format!("{call}?;"),
            "Ok(())".into(),
        ),
        (t, false) => (
            t.as_ref().map_or(String::new(), |t| format!(" -> {t}")),
            format!("let Ok(r) = {call} else {{ unreachable!() }};"),
            back.unwrap_or_default(),
        ),
    };
    format!(
        "pub fn {name}({}){ret} {{\n    {call}\n    {back}\n}}\n",
        ps.join(", ")
    )
}

/// What a printed function takes and gives, its types as they are spelled.
pub struct Face {
    pub takes: Vec<String>,
    pub gives: Option<String>,
    /// Where each of what it takes is, and each word of what it gives.
    pub from: Vec<At>,
    pub to: Vec<At>,
    /// Whether the console is handed to it, and whether it may stop.
    pub console: bool,
    pub stops: bool,
}

impl Face {
    pub fn of(g: &Game, k: u32) -> Face {
        let sig = g.sigs.get(&k);
        let t = |t: T| print::spell_t(g, &t);
        let n = sig.map_or(0, |s| s.params.len());
        let gives = sig.is_some_and(|s| !s.gives.is_empty());
        Face {
            takes: (0..n).map(|i| t(Maker::param_of(g, k, i))).collect(),
            gives: gives.then(|| t(Maker::ret_of(g, k))),
            from: sig.map_or(vec![], |s| s.params.iter().map(|p| p.at).collect()),
            to: sig.map_or(vec![], |s| s.gives.clone()),
            console: hands(g, &Callee::Fn(k)),
            stops: may_stop(g, &Callee::Fn(k)),
        }
    }
}

/// A register or a flag by its name in `guest`.
pub fn reg(at: At) -> Option<String> {
    match at {
        At::Reg(n @ 0..=12) => Some(format!("Reg::R{n}")),
        At::Flag(n @ 0..=3) => Some(format!("Reg::Flag{}", ["N", "Z", "C", "V"][n as usize])),
        At::Reg(_) | At::Flag(_) | At::Stack(_) => None,
    }
}

/// `x`, of a type, as the word that holds it, and the other way around.
pub fn word(t: &str, x: &str) -> String {
    match t {
        "u32" => x.into(),
        _ if t.starts_with("Ptr<") => format!("{x}.addr()"),
        _ => format!("{x} as u32"),
    }
}
pub fn of_word(t: &str, x: &str) -> String {
    match t {
        "u32" => x.into(),
        "bool" => format!("{x} != 0"),
        _ if t.starts_with("Ptr<") => format!("Ptr::at({x})"),
        _ => format!("{x} as {t}"),
    }
}

/// The same of what a function gives, which may be more than one word:
/// `x` is then a list of words, or from one.
pub fn to_words(t: &str, x: &str) -> Vec<String> {
    match t.starts_with('(') {
        true => (0..t.split(',').count())
            .map(|n| format!("{x}.{n}"))
            .collect(),
        false => vec![word(t, x)],
    }
}
pub fn of_words(t: &str, x: &str) -> String {
    let all = (0..t.split(',').count()).map(|n| format!("{x}[{n}]"));
    match t.starts_with('(') {
        true => format!("({})", all.collect::<Vec<_>>().join(", ")),
        false => of_word(t, &format!("{x}[0]")),
    }
}

/// What the facts say a thing is for, over where it is declared.
fn about(g: &Game, at: &Thing, indent: &str) -> String {
    let lines = g.facts.about(at).unwrap_or("").lines();
    lines.map(|l| format!("{indent}/// {l}\n")).collect()
}

fn globals(g: &Game, at: &BTreeSet<u32>) -> Result<String, String> {
    let mut out = String::from("use crate::game::*;\n\n");
    let mut named = BTreeSet::new();
    for &a in at {
        let (_, t) = (g.datum(a).filter(|d| d.0 == a)).ok_or(format!("no type at {a:#x}"))?;
        let (n, t) = (print::global_name(g, a), print::spell(g, &t));
        let kind = match rom(a) {
            true => "Data",
            false => "Ptr",
        };
        out += &about(g, &Thing::Spot(Spot::Global(a)), "");
        let _ = writeln!(out, "pub const {n}: {kind}<{t}> = {kind}::at({a:#010x});");
        named.insert(n);
    }
    out += "\n// The devices' registers.\n";
    for &(n, a, bytes) in io_regs::REGS {
        let (n, t) = (io_regs::ident(n), 8 * bytes);
        if !named.contains(&n) {
            let _ = writeln!(out, "pub const {n}: Ptr<u{t}> = Ptr::at({a:#010x});");
        }
    }
    Ok(out)
}

fn values(g: &Game) -> String {
    // Those of the facts' enums, each with what is said of it.
    let of: BTreeMap<&str, (&Thing, &str)> = (g.facts.names())
        .filter_map(|(t, n)| match t {
            Thing::Value(e, _) => Some((n.is.as_deref()?, (t, e.as_str()))),
            _ => None,
        })
        .collect();
    let one = |(n, (t, c)): (String, (T, u32))| {
        let c = match t.signed() {
            true => format!("{}", c as i32),
            false => format!("{c:#x}"),
        };
        let (mut top, mut end) = (String::new(), String::new());
        if let Some((v, e)) = of.get(n.as_str()) {
            let e = Thing::Type(e.to_string());
            top = about(g, v, "");
            let maybe = || Some(format!("{}?", g.facts.maybe(&e)?));
            let name = g.facts.name(&e).map(String::from).or_else(maybe);
            end = name.map_or(format!(" // {e}"), |n| format!(" // {e}, {n}"));
            if let Some(a) = g.facts.about(&e) {
                let _ = write!(end, ": {}", a.replace('\n', " "));
            }
        }
        let t = print::spell_t(g, &t);
        format!("{top}pub const {n}: {t} = {c};{end}\n")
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
            "\n/// `{n}`\n{}#[repr(C)]\n#[derive(Clone, Copy)]\n{body}\
             const _: () = assert!(size_of::<{name}>() == {:#x});\n",
            about(g, &Thing::Type(n.clone()), ""),
            d.size
        );
    }
    out
}

/// The bytes Rust puts a `t` at a multiple of.
pub(crate) fn align(g: &Game, t: &Ty) -> u32 {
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

fn fields(g: &Game, of: &str, name: &str, l: Layout) -> String {
    let mut out = format!("pub struct {name} {{\n");
    let mut at = 0;
    let pad = |from: u32, to: u32| match to - from {
        0 => String::new(),
        n => format!("    _{from:x}: [u8; {n:#x}],\n"),
    };
    for (f, o, t) in &l.fields {
        let t = g.field(of, *o, t);
        out += &pad(at, *o);
        out += &about(g, &Thing::Spot(Spot::Field(of.into(), *o)), "    ");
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
        let o = (l.fields.iter().find(|f| f.0 == b.storage)).map_or(0, |f| f.1);
        let at = Spot::Bits(of.into(), o, lo, n);
        out += &about(g, &Thing::Spot(at), "    ");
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
            out += &match n.starts_with("union ") {
                true => about(g, &Thing::Spot(Spot::Member(n.into(), f.into())), "    "),
                false => about(g, &Thing::Spot(Spot::Field(n.into(), o)), "    "),
            };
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
