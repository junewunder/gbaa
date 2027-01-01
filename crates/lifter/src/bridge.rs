//! The functions of a crate of ours ([`crate::whole`]) in a game that
//! today's lifter (`codegen::native`) builds, which keeps the rest. All that
//! knows of both is made here, and goes with that lifter (#179, #185).
//!
//! Theirs to ours: each of ours is a stand-in to them (`gbaa-lift --replace
//! standins.toml`), the function of their calls and of pointers alike, in
//! the one shape they have for it: the stack's lowest address and r0 to r3.
//! Ours to theirs: through their table of all functions, in the same shape.
//! Further arguments are on the stack, where the machine has them.

use crate::game::Game;
use crate::print::func_name;
use crate::whole::{Crate, Face, of_word, whole, word};
use std::fmt::Write;
use std::path::Path;

/// Their side: a module of their crate.
const THEIRS: &str = include_str!("bridge/theirs.rs.txt");

/// The functions `ks` of `g` as a crate, with what their lift takes in to
/// call them: `standins.toml`, and `bridge.rs`, a module for it.
pub fn bridge(g: &mut Game, ks: &[u32], guest: &Path) -> Result<Crate, String> {
    let mut c = whole(g, ks, guest)?;
    let mut entries = String::from(
        "//! Each function as the machine calls it: with r0 to r3, and the rest of its\n\
         //! arguments up from the stack's lowest address.\n\nuse crate::game::*;\n\n\
         /// What r0 to r3 have where C says nothing of them: none that reads one\n\
         /// gets what would do by chance.\n\
         pub const JUNK: [u32; 4] = [0xbad0_0bad, 0xbad1_1bad, 0xbad2_2bad, 0xbad3_3bad];\n",
    );
    let mut standins = String::new();
    for (&k, calls) in &c.calls {
        entries += &entry(g, k);
        // Their table keeps what it is told of.
        let theirs: Vec<String> = (calls.iter().filter(|k| c.missing.contains_key(k)))
            .map(|k| format!("{k:#010x}"))
            .collect();
        let calls = match theirs.is_empty() {
            true => String::new(),
            false => format!("    // Calls {}.\n", theirs.join(", ")),
        };
        let _ = write!(
            standins,
            "[[standin]]\nentry = {k:#010x}\nwhy = \"the new lifter's\"\ncode = '''\n\
             pub fn f_{k:08x}(g: &mut Game, sp: u32, a: [u32; 4]) -> Result<[u32; 4], Exit> {{\n\
             {calls}    crate::bridge::enter(g, sp, a, game::entries::e_{k:08x})\n}}\n'''\n\n"
        );
    }
    c.files.insert("src/entries.rs".into(), entries);
    let lib = c.files.get_mut("src/lib.rs").unwrap();
    *lib += "pub mod entries;\n";
    c.files.insert("standins.toml".into(), standins);
    c.files.insert("bridge.rs".into(), THEIRS.into());
    Ok(c)
}

/// Not `f_`: they put a function's name for that wherever they see it.
fn entry(g: &Game, k: u32) -> String {
    let f = Face::of(g, k);
    let mut args: Vec<String> = (f.takes.iter().enumerate())
        .map(|(i, t)| match i {
            0..4 => of_word(t, &format!("a[{i}]")),
            _ => of_word(t, &format!("g[Ptr::<u32>::at(g.sp + {})]", 4 * (i - 4))),
        })
        .collect();
    if f.console {
        args.push("g".into());
    }
    let call = format!("{}({})", func_name(g, k), args.join(", "));
    let call = call + if f.stops { "?" } else { "" };
    let (r, r0) = match &f.gives {
        Some(t) => (format!("let r = {call}"), word(t, "r")),
        None => (call, "JUNK[0]".into()),
    };
    format!(
        "\npub fn e_{k:08x}(a: [u32; 4], g: &mut Game) -> Result<[u32; 4], Exit> {{\n    \
         {r};\n    Ok([{r0}, JUNK[1], JUNK[2], JUNK[3]])\n}}\n"
    )
}
