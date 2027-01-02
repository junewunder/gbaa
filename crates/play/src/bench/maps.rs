//! Pokémon Emerald's maps: the ROM's `gMapGroups`, read through the names
//! map's own types. The player enters each where there is room to walk.
use super::{
    Value,
    compare::{Action, Route},
    sweep::Rom,
};
use crate::expr::Place;
use codegen::names::SourceMap;
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet, VecDeque};

/// Frames to wait for a map to load.
const MAX: usize = 300;
/// The squares to walk each way, at most, and the frames one takes.
const STEPS: i32 = 3;
const STEP_FRAMES: i32 = 16;
/// How many people the game keeps track of at once.
const PEOPLE: u32 = 16;
const WAYS: [(&str, &str, i32, i32); 4] = [
    ("down", "up", 0, 1),
    ("up", "down", 0, -1),
    ("left", "right", -1, 0),
    ("right", "left", 1, 0),
];

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Maps {
    /// The start in games.toml that each map is reached from.
    start: String,
    /// What makes the game load a map, besides which one and where.
    set: BTreeMap<String, Value>,
    /// Holds once the map is loaded.
    loaded: String,
    /// The fade, after which the player must still be on the map, and the
    /// time to stand there before walking.
    fade: String,
    stand: String,
    /// All hold while the player has the controls. If not after the stand,
    /// a script of the map's own has them, and the map is loaded again.
    free: Vec<String>,
    /// What to set then, so that no script takes them before the walk.
    quiet: BTreeMap<String, Value>,
    /// What to set before each walk, and before the way back.
    walk: BTreeMap<String, Value>,
}

/// A map's squares.
struct Grid {
    width: i32,
    height: i32,
    /// As the ROM has them: bits 10 and 11 block, and 12 to 15 are the height.
    squares: Vec<u16>,
    /// What steps here, or a person who stands here, would get in the way.
    taken: BTreeSet<(i32, i32)>,
}

/// Where to come in, and how far each of [`WAYS`] is open from there.
#[derive(Debug, PartialEq)]
struct Entry {
    at: (i32, i32),
    open: [i32; 4],
}

impl Grid {
    fn square(&self, (x, y): (i32, i32)) -> Option<u16> {
        let inside = (0..self.width).contains(&x) && (0..self.height).contains(&y);
        let square = self.squares[usize::try_from(y * self.width + x)
            .ok()
            .filter(|_| inside)?];
        (square & 0x0c00 == 0).then_some(square)
    }

    /// Whether a step between two squares is one the game allows: neither
    /// blocks, and they are level. Heights 0 and 15 go with any.
    fn step(&self, from: (i32, i32), to: (i32, i32)) -> bool {
        let (Some(a), Some(b)) = (self.square(from), self.square(to)) else {
            return false;
        };
        let (a, b) = (a >> 12, b >> 12);
        a == b || [a, b].iter().any(|h| matches!(h, 0 | 15))
    }

    fn open(&self, at: (i32, i32)) -> [i32; 4] {
        WAYS.map(|(_, _, dx, dy)| {
            let to = |n| (at.0 + n * dx, at.1 + n * dy);
            let free = |n: &i32| self.step(to(n - 1), to(*n)) && !self.taken.contains(&to(*n));
            (1..=STEPS).take_while(free).count() as i32
        })
    }

    /// Every square that can be walked to from `doors`, or if there is none,
    /// or nothing can, every square that doesn't block.
    fn reached(&self, doors: &[(i32, i32)]) -> Vec<(i32, i32)> {
        let around = |(x, y): (i32, i32)| WAYS.map(|(_, _, dx, dy)| (x + dx, y + dy));
        // A door itself may block, so that walking into it opens it.
        let mut next: VecDeque<_> = doors
            .iter()
            .flat_map(|&door| around(door).into_iter().chain([door]))
            .filter(|&at| self.square(at).is_some())
            .collect();
        let mut seen: BTreeSet<_> = next.iter().copied().collect();
        while let Some(at) = next.pop_front() {
            for to in around(at) {
                if self.step(at, to) && seen.insert(to) {
                    next.push_back(to);
                }
            }
        }
        if seen.is_empty() {
            let all = (0..self.height).flat_map(|y| (0..self.width).map(move |x| (x, y)));
            seen.extend(all.filter(|&at| self.square(at).is_some()));
        }
        seen.into_iter().collect()
    }

    /// The square open the most ways, and of those the nearest to the first
    /// door, or to the middle of a map with none.
    fn entry(&self, doors: &[(i32, i32)]) -> Entry {
        let middle = (self.width / 2, self.height / 2);
        let near = doors.first().copied().unwrap_or(middle);
        self.reached(doors)
            .into_iter()
            .filter(|at| !self.taken.contains(at))
            .map(|at| Entry {
                at,
                open: self.open(at),
            })
            .min_by_key(|Entry { at, open }| {
                let ways = open.iter().filter(|n| **n > 0).count();
                let far = (at.0 - near.0).abs() + (at.1 - near.1).abs();
                (std::cmp::Reverse(ways), far)
            })
            .unwrap_or(Entry {
                at: near,
                open: [0; 4],
            })
    }
}

/// Reads the ROM's own structs by their names in the names map.
struct Reader<'a> {
    map: &'a SourceMap,
    rom: &'a Rom<'a>,
}

impl Reader<'_> {
    fn number(&self, text: &str) -> Result<u32, String> {
        Ok(Place::find(self.map, self.rom, text)?.number(self.rom))
    }

    /// Where the `n` events called `list` are.
    fn events(&self, header: &str, list: &str, n: &str) -> Result<Vec<(i32, i32)>, String> {
        let count = self.number(&format!("{header}->events->{n}"))?;
        let axis = |i, axis| {
            let at = self.number(&format!("{header}->events->{list}[{i}].{axis}"))?;
            Ok::<_, String>(i32::from(at as u16 as i16))
        };
        (0..count)
            .map(|i| Ok((axis(i, "x")?, axis(i, "y")?)))
            .collect()
    }

    fn entry(&self, header: &str) -> Result<Entry, String> {
        let layout = |field| self.number(&format!("{header}->mapLayout->{field}"));
        let (width, height, squares) = (layout("width")?, layout("height")?, layout("map")?);
        let squares = (0..width * height)
            .map(|i| self.rom.u16(squares + 2 * i))
            .collect::<Result<_, _>>()?;
        let (mut doors, mut taken) = (Vec::new(), BTreeSet::new());
        if self.number(&format!("{header}->events"))? != 0 {
            doors = self.events(header, "warps", "warpCount")?;
            taken.extend(&doors);
            taken.extend(self.events(header, "coordEvents", "coordEventCount")?);
            taken.extend(self.events(header, "objectEvents", "objectEventCount")?);
        }
        let grid = Grid {
            width: width as i32,
            height: height as i32,
            squares,
            taken,
        };
        Ok(grid.entry(&doors))
    }

    /// The groups' lists, each of which ends where the next starts, and the
    /// last at the table of them. That ends at what can't be a list.
    fn groups(&self) -> Result<Vec<u32>, String> {
        let table = Place::find(self.map, self.rom, "gMapGroups")?.addr;
        let mut lists: Vec<u32> = Vec::new();
        loop {
            let list = self.rom.u32(table + 4 * lists.len() as u32)?;
            if list >= table || list <= lists.last().copied().unwrap_or(0x0800_0000) {
                break;
            }
            lists.push(list);
        }
        let ends = lists.iter().skip(1).chain([&table]);
        Ok(lists.iter().zip(ends).map(|(a, b)| (b - a) / 4).collect())
    }
}

/// What to press to walk each open way, the coordinate that changes, and what
/// to press to walk back. A turn takes less than a step, so a step that a turn
/// came before ends in the wait.
fn walk(open: [i32; 4]) -> Vec<(String, &'static str, String)> {
    let there = WAYS.iter().zip(open).filter(|(_, n)| *n > 0);
    there
        .map(|((way, back, dx, _), n)| {
            let held = n * STEP_FRAMES;
            let keys = |way| format!("{way}:{held} wait:{STEP_FRAMES}");
            let axis = match dx {
                0 => "gSaveBlock1Ptr->pos.y",
                _ => "gSaveBlock1Ptr->pos.x",
            };
            (keys(way), axis, keys(back))
        })
        .collect()
}

impl Maps {
    pub(super) fn routes(&self, rom: &Rom, map: &SourceMap) -> Result<Vec<Route>, String> {
        let reader = Reader { map, rom };
        let mut routes = Vec::new();
        for (group, maps) in (0..).zip(reader.groups()?) {
            for number in 0..maps {
                let header = format!("gMapGroups[{group}][{number}]");
                let at = reader.number(&header)?;
                let name = map.data.get(&at).map_or("unnamed", |item| &item.name);
                let entry = reader.entry(&header)?;
                routes.push(self.route(
                    &format!("{group}-{number}-{name}"),
                    [group, number],
                    &entry,
                ));
            }
        }
        Ok(routes)
    }

    fn route(&self, name: &str, [group, number]: [u32; 2], entry: &Entry) -> Route {
        let mut set = self.set.clone();
        let (group_at, number_at) = (
            "gSaveBlock1Ptr->location.mapGroup",
            "gSaveBlock1Ptr->location.mapNum",
        );
        for (field, value) in [
            (group_at, group),
            (number_at, number),
            ("gSaveBlock1Ptr->pos.x", entry.at.0 as u32),
            ("gSaveBlock1Ptr->pos.y", entry.at.1 as u32),
        ] {
            set.insert(field.into(), Value::Number(value));
        }
        let here = vec![
            format!("{group_at} == {group}"),
            format!("{number_at} == {number}"),
            self.loaded.clone(),
        ];
        let load = |unless| Action {
            keys: "wait:1".into(),
            until: Some(self.loaded.clone()),
            max: Some(MAX),
            set: set.clone(),
            unless,
            ..Action::default()
        };
        let mut step = vec![
            load(Vec::new()),
            Action {
                keys: self.fade.clone(),
                expect: here.clone(),
                ..Action::default()
            },
        ];
        step.push(Action {
            keys: self.stand.clone(),
            ..Action::default()
        });
        // A trainer who sees the player would take the controls too.
        let alone = |set: &BTreeMap<String, Value>| {
            let sees = (0..PEOPLE).map(|i| format!("gObjectEvents[{i}].trainerType"));
            let mut set = set.clone();
            set.extend(sees.map(|sees| (sees, Value::Number(0))));
            set
        };
        let ways = walk(entry.open);
        if !ways.is_empty() {
            step.push(load([here, self.free.clone()].concat()));
            step.push(Action {
                keys: self.fade.clone(),
                set: alone(&self.quiet),
                ..Action::default()
            });
        }
        for (there, axis, back) in ways {
            step.push(Action {
                keys: there,
                set: alone(&self.walk),
                moves: Some(axis.into()),
                ..Action::default()
            });
            step.push(Action {
                keys: back,
                set: alone(&self.walk),
                ..Action::default()
            });
        }
        let mut route = Route::new(name.into(), self.start.clone(), step);
        route.walks = true;
        route
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    /// `#` blocks, a digit is a square of that height.
    fn grid(rows: &[&str], taken: &[(i32, i32)]) -> Grid {
        let square = |c: char| c.to_digit(10).map_or(0x0c00, |h| (h as u16) << 12);
        Grid {
            width: rows[0].len() as i32,
            height: rows.len() as i32,
            squares: rows.iter().flat_map(|r| r.chars().map(square)).collect(),
            taken: taken.iter().copied().collect(),
        }
    }

    #[test]
    fn the_player_comes_in_near_the_door_where_most_ways_are_open() {
        let room = grid(
            &["#######", "#33333#", "#33333#", "#33333#", "###3###"],
            &[],
        );
        let entry = room.entry(&[(3, 4)]);
        assert_eq!(entry.at, (3, 3));
        assert_eq!(entry.open, [1, 2, 2, 2]);
        // The same with somebody above the door, and the door to be left alone.
        let room = Grid {
            taken: [(3, 2), (3, 4)].into(),
            ..room
        };
        let entry = room.entry(&[(3, 4)]);
        assert_eq!((entry.at, entry.open), ((2, 3), [0, 2, 1, 3]));
    }

    #[test]
    fn no_way_leads_over_a_ledge_or_to_where_the_door_does_not() {
        // The right side is higher, and the far left is walled off.
        let map = grid(&["3#3344", "3#3344", "3#3344"], &[]);
        let entry = map.entry(&[(2, 0)]);
        assert_eq!((entry.at, entry.open), ((2, 1), [1, 1, 0, 1]));
        // A bridge's height goes with any.
        assert!(grid(&["304"], &[]).step((0, 0), (1, 0)));
        assert!(!grid(&["34"], &[]).step((0, 0), (1, 0)));
        // Without a door, the middle; without a place to stand, no walk.
        assert_eq!(grid(&["333", "333", "333"], &[]).entry(&[]).at, (1, 1));
        let shut = grid(&["##", "##"], &[]).entry(&[]);
        assert_eq!((shut.at, shut.open), ((1, 1), [0; 4]));
    }

    /// Lists of two and one maps, the table of them, and what comes after.
    #[test]
    fn a_group_ends_where_the_next_or_the_table_starts() {
        let words = [0u32, 1, 2, 3, 0x0800_0004, 0x0800_000c, 2, 0x0800_0004];
        let map = r#"
[map]
rom_sha1 = "00"
[data]
0x08000010 = { name = "gMapGroups", type = "struct MapHeader *const *const []" }
"#;
        let map = SourceMap::from_texts("00", &[map]).unwrap();
        let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
        let reader = Reader {
            map: &map,
            rom: &Rom(&bytes),
        };
        assert_eq!(reader.groups().unwrap(), [2, 1]);
    }

    /// What holds the player is cleared before the first walk, and each walk
    /// has to move the player. A map with no open way has neither.
    #[test]
    fn a_held_player_is_freed_before_the_walks() {
        let text = fs::read_to_string("sweeps/emerald.toml").unwrap();
        let mut file: toml::Table = toml::from_str(&text).unwrap();
        let maps: Maps = file.remove("maps").unwrap().try_into().unwrap();
        let entry = |open| Entry { at: (4, 5), open };
        let route = maps.route("a", [1, 2], &entry([0, 1, 3, 0]));
        assert_eq!(route.moves(), 2);
        let steps = &route.step;
        let first = steps.iter().position(|a| a.moves.is_some()).unwrap();
        let [again, quiet] = &steps[first - 2..first] else {
            unreachable!()
        };
        assert!(
            again
                .unless
                .contains(&"sLockFieldControls == 0".to_string())
        );
        assert!(again.set.contains_key("gSaveBlock1Ptr->location.mapNum"));
        assert!(quiet.set.contains_key("gMapHeader.mapScripts"));
        assert!(quiet.set.contains_key("gObjectEvents[15].trainerType"));
        let shut = maps.route("b", [1, 2], &entry([0; 4]));
        assert!(shut.step.iter().all(|a| a.unless.is_empty()));
        assert_eq!(shut.moves(), 0);
    }

    #[test]
    fn a_walk_goes_each_open_way_and_back() {
        assert_eq!(
            walk([0, 1, 3, 0]),
            [
                ("up:16 wait:16", "gSaveBlock1Ptr->pos.y", "down:16 wait:16"),
                (
                    "left:48 wait:16",
                    "gSaveBlock1Ptr->pos.x",
                    "right:48 wait:16"
                ),
            ]
            .map(|(there, axis, back)| (there.to_string(), axis, back.to_string()))
        );
    }
}
