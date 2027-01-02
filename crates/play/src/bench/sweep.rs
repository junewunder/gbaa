//! Go to every room a game has and compare its lift with the ROM there, as a
//! case of compare-lift does, each from a start of its own. The rooms come from
//! the ROM's own table, so that none is left out: a game's file in [`SWEEPS`]
//! says where the table is, and what a door of the game sets. Emerald's file
//! has its maps ([`Maps`]), every item to use ([`Items`]) and each thing of a
//! kind to do ([`Each`]) instead.
use super::{
    Value,
    build::Failed,
    compare::{self, Action, End, How, Route},
    each::Each,
    items::Items,
    maps::Maps,
};
use crate::{
    book::{self, GameEntry},
    expr::Memory,
};
use serde::Deserialize;
use std::{collections::BTreeMap, fs, path::Path};

/// A file for each game, by its name in games.toml.
const SWEEPS: &str = "crates/play/sweeps";
/// Frames to wait for the room's record once the door is set.
const MAX: usize = 300;

/// What a game's file holds.
enum Plan {
    Rooms(Box<Sweep>),
    Things(Box<Things>),
}
/// What Emerald has, in place of rooms.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Things {
    maps: Option<Maps>,
    items: Option<Items>,
    /// Once for each kind of thing.
    #[serde(default)]
    each: Vec<Each>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Sweep {
    /// The start in games.toml that each room is reached from.
    start: String,
    /// Where the game keeps which room to go to, and where he comes in.
    level: String,
    stage: String,
    room: String,
    x: String,
    y: String,
    /// What else to set for every room.
    set: BTreeMap<String, Value>,
    /// Where the address of the loaded room's record is.
    record: String,
    table: Table,
    layout: Layout,
    kind: Vec<Kind>,
}
/// Where the ROM lists its rooms, by level and stage.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Table {
    at: u32,
    levels: u32,
    stages: u32,
}
/// Offsets in a room's record, and in a door.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Layout {
    kind: u32,
    start: u32,
    doors: u32,
    door_count: u32,
    door_size: u32,
    door_to: u32,
    /// What to take off a height in the ROM.
    rise: u16,
}
/// What to set and press in rooms of these kinds.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Kind {
    kinds: Vec<u8>,
    set: BTreeMap<String, Value>,
    /// The room is still loaded after the first, or the ROM turned him away.
    keys: Vec<String>,
}

#[derive(Debug, PartialEq)]
struct Room {
    /// Level, stage and room, as the game counts them.
    at: [u32; 3],
    record: u32,
    kind: u8,
    x: u16,
    y: u16,
}

impl Room {
    fn name(&self) -> String {
        let [level, stage, room] = self.at;
        format!("{level}-{stage}-{room}")
    }
}

pub(super) struct Rom<'a>(pub(super) &'a [u8]);
impl Rom<'_> {
    fn bytes<const N: usize>(&self, at: u32) -> Result<[u8; N], String> {
        at.checked_sub(0x0800_0000)
            .and_then(|i| self.0.get(i as usize..)?.first_chunk::<N>())
            .copied()
            .ok_or_else(|| format!("{at:#010x} is not in the ROM"))
    }
    pub(super) fn u16(&self, at: u32) -> Result<u16, String> {
        self.bytes(at).map(u16::from_le_bytes)
    }
    pub(super) fn u32(&self, at: u32) -> Result<u32, String> {
        self.bytes(at).map(u32::from_le_bytes)
    }
}
impl Memory for Rom<'_> {
    /// 0 outside it: what a table in the ROM says needs no RAM.
    fn read8(&self, addr: u32) -> u8 {
        self.bytes(addr).map_or(0, |[byte]| byte)
    }
}

/// Every room in the table, in its order. He comes in where the first door of
/// the stage that leads there does, or if none does, at the room's own start.
fn rooms(rom: &Rom, table: &Table, layout: &Layout) -> Result<Vec<Room>, String> {
    let mut found = Vec::new();
    for level in 0..table.levels {
        for stage in 0..table.stages {
            let list = rom.u32(table.at + 4 * (level * table.stages + stage))?;
            if list == 0 {
                continue;
            }
            let mut records = Vec::new();
            loop {
                match rom.u32(list + 4 * records.len() as u32)? {
                    0 => break,
                    record => records.push(record),
                }
            }
            let mut doors = BTreeMap::new();
            for record in &records {
                let first = rom.u32(record + layout.doors)?;
                for i in 0..u32::from(rom.u16(record + layout.door_count)?) {
                    let door = first + i * layout.door_size;
                    let to = u32::from(rom.u16(door)?);
                    doors.entry(to).or_insert(door + layout.door_to);
                }
            }
            for (room, &record) in (0..).zip(&records) {
                let door = doors.get(&room).copied();
                let from = door.unwrap_or(record + layout.start);
                found.push(Room {
                    at: [level, stage, room],
                    record,
                    kind: rom.bytes::<1>(record + layout.kind)?[0],
                    x: rom.u16(from)?,
                    y: rom.u16(from + 2)?.wrapping_sub(layout.rise),
                });
            }
        }
    }
    Ok(found)
}

impl Plan {
    fn load(path: &Path) -> Result<Self, String> {
        let fail = |e: &dyn std::fmt::Display| format!("{}: {e}", path.display());
        let text = fs::read_to_string(path).map_err(|e| fail(&e))?;
        let keys: toml::Table = toml::from_str(&text).map_err(|e| fail(&e))?;
        if ["maps", "items", "each"]
            .iter()
            .any(|k| keys.contains_key(*k))
        {
            let things = toml::from_str(&text).map_err(|e| fail(&e))?;
            return Ok(Self::Things(Box::new(things)));
        }
        let sweep: Sweep = toml::from_str(&text).map_err(|e| fail(&e))?;
        if sweep.kind.iter().any(|kind| kind.keys.is_empty()) {
            return Err(fail(&"a kind needs keys"));
        }
        Ok(Self::Rooms(Box::new(sweep)))
    }

    /// Every route of it, by the names it is asked for.
    fn routes(&self, entry: &GameEntry) -> Result<Vec<Route>, String> {
        let rom = book::read(&entry.rom())?;
        let rom = Rom(&rom);
        match self {
            Self::Rooms(sweep) => {
                let all = rooms(&rom, &sweep.table, &sweep.layout)?;
                all.iter().map(|room| sweep.route(room)).collect()
            }
            Self::Things(things) => {
                let map = crate::map_of(entry)?;
                let mut routes = Vec::new();
                if let Some(maps) = &things.maps {
                    routes.extend(maps.routes(&rom, &map)?);
                }
                if let Some(items) = &things.items {
                    routes.extend(items.routes(&map, &rom)?);
                }
                for each in &things.each {
                    routes.extend(each.routes(&map)?);
                }
                Ok(routes)
            }
        }
    }
}

impl Sweep {
    fn route(&self, room: &Room) -> Result<Route, String> {
        let kind = self
            .kind
            .iter()
            .find(|k| k.kinds.contains(&room.kind))
            .ok_or_else(|| format!("room {} is of kind {}, not listed", room.name(), room.kind))?;
        let mut set = self.set.clone();
        set.extend(kind.set.clone());
        let [level, stage, number] = room.at;
        for (name, value) in [
            (&self.level, level),
            (&self.stage, stage),
            (&self.room, number),
            (&self.x, room.x.into()),
            (&self.y, room.y.into()),
        ] {
            set.insert(name.clone(), Value::Number(value));
        }
        let there = format!("{} == {:#x}", self.record, room.record);
        let mut step = vec![Action {
            keys: "wait:1".into(),
            until: Some(there.clone()),
            max: Some(MAX),
            set,
            ..Action::default()
        }];
        step.extend(kind.keys.iter().map(|keys| Action {
            keys: keys.clone(),
            ..Action::default()
        }));
        step[1].expect = vec![there];
        Ok(Route::new(room.name(), self.start.clone(), step))
    }
}

/// Whether a route is one asked for: by its name, or the start of it, as a
/// room is by its stage or level.
fn asked(only: &[String], route: &str) -> bool {
    let within = |of: &String| route.strip_prefix(of.as_str());
    only.is_empty()
        || only
            .iter()
            .filter_map(within)
            .any(|rest| rest.is_empty() || rest.starts_with('-'))
}

/// The count's line, and whether everything the ROM got to was the same.
pub fn run(args: &[String]) -> Result<(String, bool), Failed> {
    let mut game = "kirby-nightmare";
    let mut how = How::default();
    let mut only = Vec::new();
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--game" => game = args.next().ok_or("--game needs a game")?,
            "--base" => how.base = Some(args.next().ok_or("--base needs a crate")?.into()),
            "--bin" => how.bin = Some(args.next().ok_or("--bin needs a program")?.into()),
            "--filled" => {
                how.filled = Some(args.next().ok_or("--filled needs a program")?.into());
            }
            "--look" => how.look = true,
            "--jobs" => {
                let n = args.next().and_then(|n| n.parse().ok());
                let n = n.filter(|n| *n > 0);
                how.jobs = Some(n.ok_or("--jobs needs a number above 0")?);
            }
            _ if arg.starts_with('-') => return Err(format!("unknown option {arg}").into()),
            _ => only.push(arg.clone()),
        }
    }
    let entry = GameEntry::named(game)?;
    let plan = Plan::load(&Path::new(SWEEPS).join(format!("{game}.toml")))?;
    let mut routes = plan.routes(&entry)?;
    routes.retain(|route| asked(&only, route.name()));
    if routes.is_empty() {
        return Err("the sweep has nothing of that name".into());
    }
    let wide = routes.iter().map(|route| route.name().len());
    let wide = wide.max().unwrap_or_default();
    let mut counts = BTreeMap::<&str, usize>::new();
    // Those that failed, by what differed or stopped.
    let mut causes = BTreeMap::<String, Vec<String>>::new();
    // How many steps should move on the ROM, for the sweeps that say so.
    let walks = routes.iter().filter(|route| route.walks);
    let tries: BTreeMap<&str, usize> = walks.map(|r| (r.name(), r.moves())).collect();
    let (mut moved, mut stayed) = (0, Vec::new());
    let look = how.look;
    let mut rams = 0;
    let shown = compare::play_all(&entry, "sweep", &routes, how, |name, outcome| {
        let (word, said, cause) = match outcome.end {
            End::Same => ("same", String::new(), None),
            End::Differs { what, frame } => {
                let said = format!("{what} from frame {frame}");
                ("different", said, Some(format!("different in {what}")))
            }
            End::Stopped {
                frame,
                function,
                why,
            } => {
                let said = format!("in {function}, frame {frame}: {why}");
                ("stopped", said, Some(format!("stopped in {function}")))
            }
            End::Skipped(why) => ("skipped", why, None),
        };
        let walks = tries.get(name).copied();
        let tried = walks.unwrap_or(0);
        let walk = match outcome.still.len() {
            _ if tried == 0 || word == "skipped" => String::new(),
            0 => format!("moved {tried} of {tried} ways"),
            n => {
                let still = outcome.still.join(", ");
                format!("moved {} of {tried} ways, not by {still}", tried - n)
            }
        };
        if walks.is_some() && word != "skipped" {
            if tried > outcome.still.len() {
                moved += 1;
            } else {
                stayed.push(name.to_string());
            }
        }
        // The same picture is no "same" of what wasn't compared, and another
        // sound isn't all that differs if RAM is wrong too.
        let all = outcome.ram.compared >= outcome.frames;
        let ram = if word == "skipped" || (all && outcome.ram.wrong.is_none()) {
            String::new()
        } else {
            rams += usize::from(!all);
            format!("RAM {}", outcome.ram.line(outcome.frames))
        };
        let parts = [said, ram, walk].into_iter().filter(|s| !s.is_empty());
        let said = parts.collect::<Vec<_>>().join("; ");
        *counts.entry(word).or_default() += 1;
        println!("{}", format!("{name:wide$} {word:9} {said}").trim_end());
        if let Some(cause) = cause {
            causes.entry(cause).or_default().push(name.into());
            if look {
                print!("{}", outcome.text);
            }
        }
    })?;
    print!("{shown}");
    let good = causes.is_empty();
    let mut causes: Vec<_> = causes.into_iter().collect();
    causes.sort_by_key(|(_, names)| std::cmp::Reverse(names.len()));
    for (cause, names) in causes {
        println!("{} {cause}: {}", names.len(), names.join(" "));
    }
    if moved > 0 || !stayed.is_empty() {
        println!(
            "moved in {moved} rooms, in {} not: {}",
            stayed.len(),
            stayed.join(" ")
        );
    }
    let count = |word| counts.get(word).copied().unwrap_or(0);
    let line = format!(
        "sweep: {} same, {} different, {} stopped, {} skipped, {} in all{}",
        count("same"),
        count("different"),
        count("stopped"),
        count("skipped"),
        routes.len(),
        match rams {
            0 => String::new(),
            n => format!("; RAM not compared to the end in {n}"),
        }
    );
    Ok((line, good))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A table of two stages, the second none, and a stage of three rooms:
    /// a door of the first leads to the second, and one of that back.
    #[test]
    fn the_rooms_are_the_tables_and_he_comes_in_by_a_door() {
        let mut rom = vec![0u8; 0x100];
        let mut put = |at: usize, bytes: &[u8]| rom[at..at + bytes.len()].copy_from_slice(bytes);
        put(0x00, &0x0800_0010u32.to_le_bytes());
        for (i, record) in [0x20u32, 0x40, 0x60].into_iter().enumerate() {
            put(0x10 + 4 * i, &(0x0800_0000 + record).to_le_bytes());
            put(record as usize, &[i as u8]);
            put(record as usize + 2, &[10 * (i as u8 + 1), 0, 50, 0]);
        }
        for (record, door, to) in [(0x20, 0x80u32, 1), (0x40, 0x90, 0)] {
            put(record + 8, &(0x0800_0000 + door).to_le_bytes());
            put(record + 12, &[1, 0]);
            put(door as usize, &[to, 0, 77, 0, 88, 0]);
        }
        let table = Table {
            at: 0x0800_0000,
            levels: 1,
            stages: 2,
        };
        let layout = Layout {
            kind: 0,
            start: 2,
            doors: 8,
            door_count: 12,
            door_size: 8,
            door_to: 2,
            rise: 3,
        };
        let found = rooms(&Rom(&rom), &table, &layout).unwrap();
        let seen: Vec<_> = found.iter().map(|r| (r.name(), r.kind, r.x, r.y)).collect();
        let want = [
            ("0-0-0", 0, 77, 85),
            ("0-0-1", 1, 77, 85),
            ("0-0-2", 2, 30, 47),
        ];
        assert_eq!(seen, want.map(|(n, k, x, y)| (n.to_string(), k, x, y)));
        let short = Rom(&rom[..0x50]);
        assert!(rooms(&short, &table, &layout).is_err());
    }

    #[test]
    fn a_stage_asks_for_its_rooms_and_no_others() {
        let only = ["1-2".to_string()];
        assert!(asked(&only, "1-2-0"));
        assert!(asked(&only, "1-2-10"));
        assert!(!asked(&only, "1-20-0"));
        assert!(!asked(&["1-2-1".to_string()], "1-2-10"));
        assert!(asked(&[], "1-2-10"));
    }

    #[test]
    fn every_sweep_reads_and_starts_where_its_game_can() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("sweeps");
        for file in fs::read_dir(root).unwrap() {
            Plan::load(&file.unwrap().path()).unwrap();
        }
    }
}
