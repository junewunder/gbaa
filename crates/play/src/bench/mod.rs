//! Hidden checks for finished attempts (docs/mod-benchmark.md). The same
//! play expressions, save and key script on both sides. Only the symbol
//! addresses and the stock pictures depend on the build.
pub mod build;
pub mod compare;
mod coverage;
mod each;
mod items;
pub mod lost;
mod maps;
mod ram;
mod runner;
pub mod series;
mod solver;
pub mod sweep;

use crate::{
    book::{self, GameEntry},
    expr::{Condition, Memory, Place, named},
    game, keys, sheet,
};
use build::Failed;
use codegen::names::SourceMap;
use runner::Runner;
use serde::Deserialize;
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
};

/// The private tasks, checks and answers.
const MODS: &str = "mods/emerald/bench";

fn mod_dir(id: &str) -> Result<PathBuf, String> {
    if !id.chars().all(|c| c.is_ascii_alphanumeric()) || id.is_empty() {
        return Err("expected a mod number or letter".into());
    }
    Ok(Path::new(MODS).join(id))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Check {
    case: Vec<Case>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Case {
    name: String,
    start: String,
    step: Vec<Step>,
}

#[derive(Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
struct Step {
    set: std::collections::BTreeMap<String, Value>,
    keys: String,
    until: Option<String>,
    max: Option<usize>,
    expect: Vec<String>,
    picture: Option<Picture>,
    trace: Option<Picture>,
}

#[derive(Clone, Deserialize)]
#[serde(untagged)]
enum Value {
    Number(u32),
    Symbol(String),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Picture {
    c: String,
    lift: String,
}

fn read(path: &Path) -> Result<Check, String> {
    let text = fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let check: Check = toml::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    if check.case.is_empty()
        || check.case.iter().any(|c| {
            !c.step
                .iter()
                .any(|s| !s.expect.is_empty() || s.picture.is_some() || s.trace.is_some())
        })
    {
        return Err(format!("{}: empty check", path.display()));
    }
    Ok(check)
}

// Keep the source map's layouts and typed names. Drop every global and
// function without a matching symbol, including the old Thumb pointers.
fn relocate(map: &mut SourceMap, elf: &[u8]) -> Result<(), String> {
    let symbols: HashMap<_, _> = disc_check::elf::read_syms(elf)
        .map_err(|e| e.to_string())?
        .into_iter()
        .filter(|s| s.global && s.section.is_some())
        .map(|s| (s.name, s.value))
        .collect();
    rebase(map, &symbols);
    Ok(())
}

fn rebase(map: &mut SourceMap, symbols: &HashMap<String, u32>) {
    for items in [&mut map.data, &mut map.functions] {
        *items = std::mem::take(items)
            .into_values()
            .filter_map(|item| {
                let addr = symbols.get(&item.name)?;
                Some((*addr, item))
            })
            .collect();
    }
}

fn play(
    g: &mut Runner,
    map: &SourceMap,
    keys: &str,
    until: Option<&str>,
    max: usize,
) -> Result<(), String> {
    let keys = keys::parse(keys)?;
    let Some(until) = until else {
        return g.play(&keys);
    };
    let cond = Condition::parse(map, until)?;
    cond.check(map, g)?;
    for key in keys.into_iter().chain(std::iter::repeat_n(0, max)) {
        g.play(&[key])?;
        if cond.holds(map, g) {
            return Ok(());
        }
    }
    Err(format!(
        "did not reach {until} after keys and {max} more frames"
    ))
}

fn edit(
    g: &mut Runner,
    map: &SourceMap,
    set: &std::collections::BTreeMap<String, Value>,
) -> Result<(), String> {
    for (name, value) in set {
        let place = Place::find(map, g, name)?;
        let mut value = match value {
            Value::Number(n) => *n,
            Value::Symbol(name) => {
                named(&map.functions, name)
                    .or_else(|| named(&map.data, name))
                    .ok_or_else(|| format!("missing symbol {name}"))?
                    .0
            }
        };
        if !matches!(place.size, 1 | 2 | 4) {
            return Err(format!("cannot set {name} as a whole scalar"));
        }
        let (low, width) = place.bits.unwrap_or((0, 8 * place.size));
        let mask = u32::MAX >> (32 - width);
        if value > mask {
            return Err(format!("{value} does not fit {name}"));
        }
        value = (g.number(place.addr, place.size) & !(mask << low)) | (value << low);
        for i in 0..place.size {
            g.write(place.addr + i, (value >> (8 * i)) as u8)?;
        }
    }
    Ok(())
}

fn step(g: &mut Runner, map: &SourceMap, s: &Step, native: bool) -> Result<(), String> {
    edit(g, map, &s.set)?;
    if let Some(trace) = &s.trace {
        // Compare every picture in a fixed-length control, including
        // animations which have ended by the final checkpoint.
        let keys = keys::parse(&s.keys)?;
        if keys.is_empty() || s.until.is_some() {
            return Err("trace needs fixed-length keys".into());
        }
        let mut digest = game::hash(&[]);
        for key in keys {
            g.play(&[key])?;
            digest = game::extend_hash(digest, g.picture());
        }
        trace.check(native, digest)?;
    } else {
        play(g, map, &s.keys, s.until.as_deref(), s.max.unwrap_or(600))?;
    }
    for text in &s.expect {
        let cond = Condition::parse(map, text)?;
        if !cond.holds(map, g) {
            let p = Place::find(map, g, &cond.left)?;
            return Err(format!("expected {text}, got {}", p.show(map, g)));
        }
    }
    if let Some(pic) = &s.picture {
        pic.check(native, game::hash(g.picture()))?;
    }
    Ok(())
}

impl Picture {
    fn check(&self, native: bool, digest: u64) -> Result<(), String> {
        let expected = if native { &self.lift } else { &self.c };
        let got = format!("{digest:016x}");
        if &got != expected {
            return Err(format!("picture {got}, expected {expected}"));
        }
        Ok(())
    }
}

fn start(
    game: &GameEntry,
    map: &SourceMap,
    path: &Path,
    native: bool,
    name: &str,
) -> Result<Runner, String> {
    let start = game.start(name)?;
    let save = book::read(&book::data(
        start.save.as_deref().ok_or("need a cartridge save")?,
    ))?;
    let mut g = Runner::start(path, native, &save)?;
    play(
        &mut g,
        map,
        &start.keys,
        start.until.as_deref(),
        start.max.unwrap_or(1200),
    )?;
    if let Some(then) = &start.then {
        g.play(&keys::parse(then)?)?;
    }
    Ok(g)
}

fn case(g: &mut Runner, map: &SourceMap, test: &Case) -> Result<(), String> {
    for (i, s) in test.step.iter().enumerate() {
        if let Err(e) = step(g, map, s, matches!(g, Runner::Lift(_))) {
            let file = Path::new(build::OUT).join("failed.png");
            sheet::write(&file, &[(i + 1, Box::new(*g.picture()))])?;
            return Err(format!("step {}: {e} ({})", i + 1, file.display()));
        }
    }
    Ok(())
}

/// `check-mod`. A verdict against the attempt starts with `FAIL ID SIDE /`
/// and the failed step's name, which `series` records. Anything else wrong
/// is the machine's.
pub fn run(args: &[String]) -> Result<String, Failed> {
    let [id, side, attempt] = args else {
        return Err("check-mod ID lift|c ATTEMPT".into());
    };
    let dir = mod_dir(id)?;
    let game = GameEntry::named("emerald")?;
    let tests = read(&dir.join("check.toml"))?;
    let control = read(&Path::new(MODS).join("control.toml"))?;
    fs::create_dir_all(build::OUT).map_err(|e| e.to_string())?;
    // Every check builds in the same folders: they take turns.
    let lock = Path::new(build::OUT).join("check.lock");
    let _turn = fs::File::create(&lock)
        .and_then(|f| f.lock().map(|()| f))
        .map_err(|e| format!("{}: {e}", lock.display()))?;
    let mut map = crate::map_of(&game)?;
    // Before the build, so that a missing save is no verdict.
    for test in control.case.iter().chain(&tests.case) {
        if let Some(save) = game.start(&test.start)?.save {
            book::read(&book::data(&save)).map_err(Failed::could_not_run)?;
        }
    }
    let attempt = Path::new(attempt);
    let built = match side.as_str() {
        "lift" => build::lift(&game, attempt),
        "c" => build::c(attempt),
        "native-bin" | "rom" => Ok(attempt.into()),
        _ => return Err("side must be lift or c".into()),
    };
    let path = built.map_err(|e| Failed {
        why: format!("FAIL {id} {side} / build: {}", e.why),
        ..e
    })?;
    let native = matches!(side.as_str(), "lift" | "native-bin");
    if !native {
        relocate(&mut map, &book::read(&path.with_extension("elf"))?)?;
    }
    // Rewind only the interpreter, and only to a snapshot of this very
    // attempt. Native programs always boot from the cartridge save.
    let mut starts = HashMap::new();
    for test in control.case.iter().chain(&tests.case) {
        let fail = |e: String| format!("FAIL {id} {side} / {}: {e}", test.name);
        if native {
            let mut g = start(&game, &map, &path, true, &test.start).map_err(fail)?;
            case(&mut g, &map, test).map_err(fail)?;
        } else {
            use std::collections::hash_map::Entry;
            let (g, snapshot) = match starts.entry(&test.start) {
                Entry::Vacant(v) => {
                    let mut g = start(&game, &map, &path, false, &test.start).map_err(fail)?;
                    let Runner::C(machine) = &mut g else {
                        unreachable!()
                    };
                    let snapshot = game::state(machine);
                    v.insert((g, snapshot))
                }
                Entry::Occupied(o) => o.into_mut(),
            };
            let Runner::C(machine) = g else {
                unreachable!()
            };
            game::load(machine, snapshot).map_err(fail)?;
            case(g, &map, test).map_err(fail)?;
        }
        println!("PASS {id} {side} / {}", test.name);
    }
    Ok(format!("PASS {id} {side}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::expr::Memory;

    #[test]
    fn rebuilt_addresses_replace_both_sides_of_a_condition() {
        let mut map = SourceMap::from_texts(
            "00",
            &[r#"
[map]
rom_sha1 = "00"
[functions]
0x08000041 = { name = "Tick" }
[data]
0x02000000 = { name = "callback", type = "void (*)(void)" }
0x02000004 = { name = "gone", type = "u32" }
"#],
        )
        .unwrap();
        rebase(
            &mut map,
            &[("callback".into(), 0x03000004), ("Tick".into(), 0x08000085)].into(),
        );
        struct Ram;
        impl Memory for Ram {
            fn read8(&self, addr: u32) -> u8 {
                0x08000085u32.to_le_bytes()[(addr - 0x03000004) as usize]
            }
        }
        assert!(
            Condition::parse(&map, "callback == Tick")
                .unwrap()
                .holds(&map, &Ram)
        );
        assert!(Place::find(&map, &Ram, "gone").is_err());
    }
}
