//! A whole game as a program: the crate of its functions ([`crate::whole`]),
//! and around it what plays them on the machine in `crates/console`.
//!
//! ```text
//! game/             the crate, with src/entries.rs: each function by what
//!                   it takes and gives in registers, for a call by address
//! src/main.rs       the program
//! src/hand.rs       functions written by hand, which aren't printed
//! rom.gba           the cartridge, for its data
//! report.txt        each function that isn't here, and why
//! metrics.toml      how many there are, for a script
//! ```

use crate::game::Game;
use crate::print::func_name;
use crate::value::At;
use crate::whole::{Crate, Face, of_word, reg, to_words};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;
use std::path::Path;

/// `src/hand.rs`, where a game needs none.
pub const NO_HANDS: &str = "pub const ALL: &[guest::Entry] = &[];\n";

const MAIN: &str = r#"//! A game as the lifter prints it, and the machine under it: generated
//! (crates/lifter/src/program.rs).

mod hand;

#[repr(C, align(4))]
struct Rom<B: ?Sized>(B);
static ROM: &Rom<[u8]> = &Rom(*include_bytes!("../rom.gba"));

#[unsafe(no_mangle)]
fn gbaa_rom() -> &'static [u8] {
    &ROM.0
}

fn main() -> std::process::ExitCode {
    let all = [game::entries::ALL, hand::ALL];
    console::main(env!("CARGO_PKG_NAME"), &all, game::entries::MISSING)
}
"#;

/// The functions a `hand.rs` has: each line of a list of entries that starts
/// with an address.
pub fn by_hand(text: &str) -> BTreeSet<u32> {
    let at = |l: &str| {
        let (at, _) = l.trim_start().strip_prefix("(0x")?.split_once(',')?;
        Some(u32::from_str_radix(&at.replace('_', ""), 16).ok()? & !1)
    };
    text.lines().filter_map(at).collect()
}

/// What a program is called, if nobody says.
pub const NAME: &str = "printed-game";

/// The program `name` of `c`, on the crates in `crates`; `rom.gba` and
/// `src/hand.rs` are for who writes it to put there.
pub fn program(g: &Game, mut c: Crate, crates: &Path, name: &str) -> Crate {
    let report = (c.failed.iter())
        .map(|(k, why)| format!("{k:#010x} {}: {why}\n", func_name(g, *k)))
        .collect();
    c.files.insert("src/entries.rs".into(), entries(g, &c));
    *c.files.get_mut("src/lib.rs").unwrap() += "pub mod entries;\n";
    // Cargo knows a crate by its package's name and its place under its
    // program: two games' would be one in a target directory they share.
    let toml = c.files.get_mut("Cargo.toml").unwrap();
    *toml = toml.replace("name = \"game\"", &format!("name = \"{name}-game\""));
    *toml += "\n[lib]\nname = \"game\"\n";
    let files = std::mem::take(&mut c.files).into_iter();
    c.files = files.map(|(p, t)| (format!("game/{p}"), t)).collect();
    let of = |name: &str| format!("{name} = {{ path = {:?} }}\n", crates.join(name));
    let head = format!(
        "[package]\nname = {name:?}\nversion = \"0.0.0\"\nedition = \"2024\"\n\
         publish = false\n\n[workspace]\nexclude = [\"game\"]\n\n\
         # Junk in the locals that nobody sets, for `gbaa-play compare-lift`.\n[features]\nfill = [\"game/fill\"]\n\n\
         [dependencies]\n\
         game = {{ path = \"game\", package = \"{name}-game\" }}\n"
    );
    // As for the crate alone.
    let wraps = "\n[profile.dev]\noverflow-checks = false\ndebug-assertions = false\n";
    let toml = [&head, &of("console"), &of("guest"), wraps].concat();
    c.files.insert("Cargo.toml".into(), toml);
    c.files.insert("src/main.rs".into(), MAIN.into());
    let (written, failed, missing) = (c.calls.len(), c.failed.len(), c.missing.len());
    let metrics = format!(
        "# Of the game's functions, those written here, and those called that aren't.\n\
         functions = {}\nwritten = {written}\nmissing = {missing}\n",
        written + failed
    );
    c.files.insert("metrics.toml".into(), metrics);
    c.files.insert("report.txt".into(), report);
    c
}

fn entries(g: &Game, c: &Crate) -> String {
    let mut out = String::from(
        "//! Each function as a call by its address has it.\n\n\
         use crate::game::*;\nuse guest::*;\n\npub const ALL: &[Entry] = &[\n",
    );
    for &k in c.calls.keys() {
        let _ = writeln!(out, "    ({k:#010x}, {}),", entry(g, k));
    }
    out += "];\n\n/// Those that aren't here, and why.\npub const MISSING: &[(u32, &str)] = &[\n";
    let all: BTreeMap<_, _> = c.failed.iter().chain(&c.missing).collect();
    for (k, why) in all {
        let _ = writeln!(
            out,
            "    ({k:#010x}, {:?}),",
            format!("{}: {why}", func_name(g, *k))
        );
    }
    out + "];\n"
}

fn entry(g: &Game, k: u32) -> String {
    let f = Face::of(g, k);
    let mut args: Vec<String> = (f.takes.iter().zip(&f.from))
        .map(|(t, at)| match (at, reg(*at)) {
            (_, Some(r)) => of_word(t, &format!("r.takes({r})")),
            (At::Stack(n), _) => of_word(t, &format!("g[Ptr::<u32>::at(g.sp + {})]", 4 * n)),
            _ => unreachable!("{k:#x} takes {at}"),
        })
        .collect();
    if f.console {
        args.push("g".into());
    }
    let stops = if f.stops { "?" } else { "" };
    let call = format!("{}({}){stops}", func_name(g, k), args.join(", "));
    match &f.gives {
        Some(t) => {
            let all: Vec<String> = (f.to.iter().zip(to_words(t, "x")))
                .map(|(at, x)| format!("({}, {x})", reg(*at).expect("no result is on the stack")))
                .collect();
            format!(
                "|r, g| {{ let x = {call}; r.gives(&[{}]); Ok(()) }}",
                all.join(", ")
            )
        }
        None => format!("|r, g| {{ {call}; r.gives(&[]); Ok(()) }}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hand_says_what_it_has() {
        let text = "pub const ALL: &[Entry] = &[\n    (0x0800_0194, guard),\n    \
                    (0x80001c9, |r, g| back(r, g)),\n];\nconst A: u32 = f(0x0300_0000, 1);\n";
        assert_eq!(by_hand(text), [0x0800_0194, 0x0800_01c8].into());
        assert_eq!(by_hand(NO_HANDS), BTreeSet::new());
    }
}
