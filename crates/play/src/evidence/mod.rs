//! `gbaa-play evidence GAME`: a record of what each function of a game does
//! while its cases play, for whoever names the functions: where in the game
//! each runs, for what, and a picture. docs/evidence.md says how to read it.
//!
//! The cases play on the ROM in the interpreter, as in `compare-lift`: it
//! shows each store and who made it. Beside it a build of the lift counts the
//! calls, if there is a lift, for as long as it goes on as the ROM does.

mod draw;
mod hardware;
mod look;
mod program;
mod record;
mod sets;
mod shadow;
mod text;
mod watch;

use crate::bench::build;
use crate::bench::compare::{self, Eyes};
use crate::bench::lost::Lost;
use crate::book::{self, GameEntry};
use crate::expr::Place;
use crate::game::Game;
use codegen::names::SourceMap;
use look::Looks;
use program::Program;
use record::{Case, Record};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use watch::{Objects, Recorder};

/// What a game's `mods/GAME/evidence.toml` says. Without one there are no
/// objects and one scene.
#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    objects: Option<ObjectSettings>,
    /// The tables of the kinds' graphics.
    sets: Vec<sets::Table>,
    /// What tells two scenes apart, the one that says most first.
    scene: Vec<Part>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ObjectSettings {
    /// The address of the running object's slot, a word.
    running: u32,
    /// The address of the slots' kinds, a halfword each, 0xffff for none.
    kinds: u32,
    slots: u32,
    first: Option<First>,
}

/// The table in ROM of each kind's first function.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct First {
    /// Where kind 0's is.
    table: u32,
    stride: u32,
    count: u16,
}

/// A variable of 16 bits at most, as the screen or the room.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Part {
    /// What it numbers.
    of: String,
    /// The variable, as gbaa-play reads one.
    number: String,
    /// What each number was seen to be.
    #[serde(default)]
    names: BTreeMap<String, String>,
}

/// The most [`Part`]s whose numbers fit in a scene's.
const PARTS: usize = 2;

struct Watcher<'a> {
    recorder: Recorder<'a>,
    looks: Looks,
    map: &'a SourceMap,
    scene: &'a [Part],
    /// The functions that the lift counts, by their places.
    lifted: &'a [u16],
}

impl Eyes for Watcher<'_> {
    fn frame(&mut self, game: &mut Game, _: &mut Lost) {
        let scene = self.scene.iter().fold(0, |scene, part| {
            // Checked before any case ran.
            let place = Place::find(self.map, game, &part.number).expect("a variable");
            scene << 16 | place.number(game) & 0xffff
        });
        self.recorder.frame(game, scene);
        self.looks.frame(&self.recorder, game);
    }

    fn counts(&mut self, counts: &[(u32, u32)]) {
        self.recorder.counted(self.lifted, counts);
    }
}

/// Each kind's set, from the tables.
fn sets(program: &Program, tables: &[sets::Table]) -> Result<BTreeMap<u16, sets::Set>, String> {
    let mut all = BTreeMap::new();
    for table in tables {
        for n in 0..table.count {
            let at = table.table + 4 * u32::from(n);
            let set = match program.word(at) {
                Some(0) => continue,
                Some(set) => sets::read(program, set),
                None => None,
            };
            let set = set.ok_or(format!("sets: {at:#010x} leads to no set"))?;
            all.insert(table.kind + n, set);
        }
    }
    Ok(all)
}

const USAGE: &str = "usage: gbaa-play evidence GAME [--out DIR] [--lift DIR] [--jobs N] [CASE...]";

/// Play the cases, write the folder, and say in a line what it holds.
pub fn run(args: &[String]) -> Result<String, String> {
    let mut args = args.iter();
    let game = args.next().ok_or(USAGE)?;
    let mut out = Path::new("out/evidence").join(game);
    let (mut lift, mut jobs, mut only) = (None, None, Vec::new());
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--out" => out = PathBuf::from(args.next().ok_or("--out needs a folder")?),
            "--lift" => lift = Some(PathBuf::from(args.next().ok_or("--lift needs a folder")?)),
            "--jobs" => {
                let n = args.next().and_then(|n| n.parse().ok()).filter(|n| *n > 0);
                jobs = Some(n.ok_or("--jobs needs a number above 0")?);
            }
            _ if arg.starts_with('-') => return Err(format!("unknown option {arg}\n{USAGE}")),
            _ => only.push(arg.clone()),
        }
    }
    let entry = GameEntry::named(game)?;
    if let Some(why) = &entry.held_out {
        return Err(format!("{game} is held out: {why}"));
    }
    let file = Path::new("mods").join(game).join("evidence.toml");
    let settings: Settings = match file.is_file() {
        true => {
            let text = std::fs::read_to_string(&file);
            let text = text.map_err(|e| format!("{}: {e}", file.display()))?;
            toml::from_str(&text).map_err(|e| format!("{}: {e}", file.display()))?
        }
        false => Settings::default(),
    };
    text::prepare(&out)?;
    let map = crate::map_of(&entry)?;
    let rom: &'static [u8] = Box::leak(book::read(&entry.rom())?.into_boxed_slice());
    if settings.scene.len() > PARTS {
        return Err(format!("{}: more than {PARTS} scene parts", file.display()));
    }
    let booted = crate::game::boot(rom.to_vec());
    for part in &settings.scene {
        let place = Place::find(&map, &*booted, &part.number)?;
        if place.size > 2 {
            return Err(format!("{}: over 16 bits", part.number));
        }
    }
    let program = Program::read(rom)?;
    let sets = sets(&program, &settings.sets)?;
    let objects = settings.objects.as_ref().map(|o| Objects {
        running: o.running,
        kinds: o.kinds,
        slots: o.slots,
    });
    // One named has to be there.
    let usual = Path::new("out").join(format!("lift-{game}"));
    let lift = lift.or(usual.is_dir().then_some(usual));
    let lift = lift.map(|base| build::counting(&base, &entry).map_err(String::from));
    let lift = lift.transpose()?;
    let (bin, keys) = lift.unzip();
    let keys = keys.unwrap_or_default().into_iter();
    let lifted: Vec<u16> = keys
        .map(|key| match program.at(key & !1) {
            f if f != program::NONE && program.starts_at(f, key & !1) => f,
            _ => program::NONE,
        })
        .collect();
    let mut record = Record::default();
    compare::watch(
        &entry,
        &only,
        jobs,
        bin.as_deref(),
        |case| Watcher {
            recorder: Recorder::new(&program, objects, case as u16),
            looks: Looks::default(),
            map: &map,
            scene: &settings.scene,
            lifted: &lifted,
        },
        |watcher| Case::new(watcher.recorder, watcher.looks),
        |name, case, counted| record.add(name, case, counted),
    )?;
    text::Text {
        program: &program,
        record: &record,
        settings: &settings,
        map: &map,
        out: &out,
        sets,
        pictures: Default::default(),
    }
    .write()
}
