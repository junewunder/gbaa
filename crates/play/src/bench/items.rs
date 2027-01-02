//! The routes of a sweep that uses every item Pokémon Emerald can use, each
//! from the same save, with the item alone in its pocket and a Pokémon it can
//! affect. The items come from the ROM's own table, `gItems`, by the function
//! the game calls to use each, in the field or in battle. So none is left
//! out: a function that the sweep's file doesn't list is an error.
use super::{
    Value,
    compare::{Action, Route},
};
use crate::expr::{Memory, Place};
use codegen::names::SourceMap;
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// What `gItems` and the save call the pockets, and how much each holds.
const POCKETS: [u32; 5] = [30, 16, 64, 46, 30];
const BERRIES: u32 = 4;
/// In `keys`: what presses USE in the menu an item opens. A berry's has CHECK
/// TAG above it, except in battle.
const USE: &str = "{use}";
/// And what chooses the Pokémon to use it on: the lead, or the one below.
const MON: &str = "{mon}";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Items {
    start: String,
    /// The functions that only say that an item can't be used.
    refuse: Vec<String>,
    mon: Mon,
    /// Set first, for every item.
    set: BTreeMap<String, Value>,
    /// What routes begin with, by name.
    begin: HashMap<String, Vec<Action>>,
    way: Vec<Way>,
}

/// The lead. The game keeps these encrypted with two of its numbers, which
/// are both made 0 here: that leaves them as they are.
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Mon {
    species: u16,
    experience: u32,
    friendship: u8,
    moves: [u16; 4],
    pp: [u8; 4],
    /// Each of the six.
    effort: u8,
}

/// A way to use the items of some functions.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Way {
    /// The routes' names begin with it.
    name: String,
    of: Of,
    begin: String,
    /// Whether the item is still in the bag afterwards.
    #[serde(default)]
    kept: bool,
    /// Set first.
    #[serde(default)]
    set: BTreeMap<String, Value>,
    /// After `begin`.
    step: Vec<Action>,
    #[serde(default)]
    but: Vec<But>,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Of {
    /// Those with one of these `fieldUseFunc`s.
    Field(Vec<String>),
    /// Those with one of these `battleUseFunc`s.
    Battle(Vec<String>),
    /// All in a pocket, for what the pocket itself does with them.
    Pocket(u32),
}

/// What is otherwise for some items.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct But {
    of: Vec<String>,
    kept: Option<bool>,
    #[serde(default)]
    set: BTreeMap<String, Value>,
    /// Set after `begin`, as in a battle that it starts.
    #[serde(default)]
    then: BTreeMap<String, Value>,
    species: Option<u16>,
    experience: Option<u32>,
    /// It is used on the second in the party.
    #[serde(default)]
    second: bool,
}

#[derive(Debug, PartialEq)]
struct Item {
    id: u32,
    name: String,
    pocket: u32,
    /// What uses it, if anything does.
    field: Option<String>,
    battle: Option<String>,
}

/// The game's name for an item as a route's: `GUARD SPEC.` is `guard-spec`.
fn plain(name: &str) -> String {
    let name = name.to_lowercase().replace('é', "e");
    let words = name.split(|c: char| !c.is_ascii_alphanumeric());
    let words: Vec<_> = words.filter(|word| !word.is_empty()).collect();
    words.join("-")
}

/// Every item in the ROM's table that something uses, or that is a berry.
fn items(map: &SourceMap, rom: &dyn Memory, refuse: &[String]) -> Result<Vec<Item>, String> {
    let table = Place::find(map, rom, "gItems")?;
    let size = Place::find(map, rom, "gItems[0]")?.size;
    let mut found = Vec::new();
    for id in 1..table.size / size {
        let field = |name| Place::find(map, rom, &format!("gItems[{id}].{name}"));
        let used_by = |name| {
            let key = field(name)?.number(rom);
            if key == 0 {
                return Ok(None);
            }
            let function = map.functions.get(&key);
            let function = function.ok_or_else(|| format!("item {id}: no function {key:#x}"))?;
            Ok::<_, String>(Some(function.name.clone()).filter(|name| !refuse.contains(name)))
        };
        let item = Item {
            id,
            name: plain(&field("name")?.show(map, rom)),
            pocket: field("pocket")?.number(rom),
            field: used_by("fieldUseFunc")?,
            battle: used_by("battleUseFunc")?,
        };
        if item.field.is_some() || item.battle.is_some() || item.pocket == BERRIES {
            found.push(item);
        }
    }
    Ok(found)
}

impl Of {
    fn takes(&self, item: &Item) -> bool {
        let in_list = |list: &[String], by: &Option<String>| {
            by.as_ref().is_some_and(|function| list.contains(function))
        };
        match self {
            Self::Field(list) => in_list(list, &item.field),
            Self::Battle(list) => in_list(list, &item.battle),
            Self::Pocket(pocket) => item.pocket == *pocket,
        }
    }
}

impl Mon {
    /// The four parts of its data in the order that a personality of 0 gives.
    fn words(&self) -> [u32; 12] {
        let two = |low: u16, high: u16| u32::from(low) | u32::from(high) << 16;
        let [a, b, c, d] = self.moves;
        let all = u32::from_le_bytes([self.effort; 4]);
        [
            self.species.into(),
            self.experience,
            u32::from(self.friendship) << 8,
            two(a, b),
            two(c, d),
            u32::from_le_bytes(self.pp),
            all,
            all & 0xffff,
            0,
            // Met at level 5 in Emerald (3), in a Poké Ball (4).
            (5 | 3 << 7 | 4 << 11) << 16,
            // 15 in each of the six.
            (0..6).fold(0, |ivs, i| ivs | 15 << (5 * i)),
            0,
        ]
    }

    fn set(&self, map: &SourceMap, rom: &dyn Memory) -> Result<BTreeMap<String, Value>, String> {
        let mut set = BTreeMap::new();
        let mut put = |name: String, value| set.insert(name, Value::Number(value));
        let mon = "gPlayerParty[0].box";
        let at = Place::find(map, rom, &format!("{mon}.secure"))?.addr;
        put(format!("{mon}.personality"), 0);
        put(format!("{mon}.otId"), 0);
        let mut sum = 0u16;
        for (i, word) in (0u32..).zip(self.words()) {
            put(format!("{:#010x}:u32", at + 4 * i), word);
            sum = sum.wrapping_add(word as u16);
            sum = sum.wrapping_add((word >> 16) as u16);
        }
        put(format!("{mon}.checksum"), sum.into());
        Ok(set)
    }
}

/// Only this item in its pocket, and the bag open there.
fn bag(item: &Item) -> Result<BTreeMap<String, Value>, String> {
    let pocket = item.pocket.wrapping_sub(1);
    let holds = POCKETS.get(pocket as usize);
    let holds = holds.ok_or_else(|| format!("{}: there is no such pocket", item.name))?;
    let mut set = BTreeMap::new();
    let mut put = |name: String, value| set.insert(name, Value::Number(value));
    for slot in 0..*holds {
        // The number of them is in the upper half.
        let one = if slot == 0 { item.id | 1 << 16 } else { 0 };
        put(format!("gBagPockets[{pocket}].itemSlots[{slot}]"), one);
    }
    put("gSaveBlock2Ptr->encryptionKey".into(), 0);
    put("gBagPosition.pocket".into(), pocket);
    put(format!("gBagPosition.cursorPosition[{pocket}]"), 0);
    put(format!("gBagPosition.scrollPosition[{pocket}]"), 0);
    Ok(set)
}

impl Items {
    fn route(
        &self,
        map: &SourceMap,
        rom: &dyn Memory,
        way: &Way,
        item: &Item,
    ) -> Result<Route, String> {
        let buts = || way.but.iter().filter(|but| but.of.contains(&item.name));
        let mut mon = self.mon.clone();
        let mut kept = way.kept;
        let second = buts().any(|but| but.second);
        let mut first = Action {
            keys: "wait:1".into(),
            set: self.set.clone(),
            ..Action::default()
        };
        first.set.extend(bag(item)?);
        first.set.extend(way.set.clone());
        let begin = self.begin.get(&way.begin);
        let begin = begin.ok_or_else(|| format!("{}: no begin {}", way.name, way.begin))?;
        let mut step = way.step.clone();
        for but in buts() {
            mon.species = but.species.unwrap_or(mon.species);
            mon.experience = but.experience.unwrap_or(mon.experience);
            kept = but.kept.unwrap_or(kept);
            first.set.extend(but.set.clone());
            step[0].set.extend(but.then.clone());
        }
        first.set.extend(mon.set(map, rom)?);
        let tagged = item.pocket == BERRIES && !matches!(way.of, Of::Battle(_));
        let keys = |down: bool| if down { "down a" } else { "a" };
        for action in &mut step {
            let used = action.keys.replace(USE, keys(tagged));
            action.keys = used.replace(MON, keys(second));
        }
        // The proof that it was used, and not something else. What it opens
        // may clear the first of these, so that is asked as it opens.
        step[0]
            .expect
            .push(format!("gSpecialVar_ItemId == {}", item.id));
        let last = step.len() - 1;
        step[last].expect.push(format!(
            "gBagPockets[{}].itemSlots[0].itemId == {}",
            item.pocket - 1,
            if kept { item.id } else { 0 }
        ));
        let steps = [first].into_iter().chain(begin.clone()).chain(step);
        let name = format!("{}-{}", way.name, item.name);
        Ok(Route::new(name, self.start.clone(), steps.collect()))
    }

    /// A route for each way an item is used, way by way.
    pub(super) fn routes(&self, map: &SourceMap, rom: &dyn Memory) -> Result<Vec<Route>, String> {
        let all = items(map, rom, &self.refuse)?;
        for item in &all {
            let field = |way: &&Way| matches!(way.of, Of::Field(_)) && way.of.takes(item);
            let battle = |way: &&Way| matches!(way.of, Of::Battle(_)) && way.of.takes(item);
            for (by, ways) in [
                (&item.field, self.way.iter().filter(field).count()),
                (&item.battle, self.way.iter().filter(battle).count()),
            ] {
                if let Some(by) = by
                    && ways != 1
                {
                    return Err(format!("{}: {ways} ways list {by}", item.name));
                }
            }
        }
        let mut routes = Vec::new();
        let mut names = BTreeSet::new();
        for way in &self.way {
            if way.step.is_empty() {
                return Err(format!("{}: a way needs steps", way.name));
            }
            let of: Vec<_> = all.iter().filter(|item| way.of.takes(item)).collect();
            for name in way.but.iter().flat_map(|but| &but.of) {
                if !of.iter().any(|item| item.name == *name) {
                    return Err(format!("{}: there is no {name}", way.name));
                }
            }
            for item in of {
                let route = self.route(map, rom, way, item)?;
                if !names.insert(route.name().to_string()) {
                    return Err(format!("two routes are called {}", route.name()));
                }
                routes.push(route);
            }
        }
        Ok(routes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A table of four items of 12 bytes each, and the party.
    const MAP: &str = r#"
[map]
rom_sha1 = "00"
[functions]
0x08000101 = { name = "Refuse", size = 16 }
0x08000201 = { name = "Heal", size = 16 }
0x08000301 = { name = "Throw", size = 16 }
[data]
0x08000000 = { name = "gItems", size = 60, type = "const struct Item [5]" }
0x02000000 = { name = "gPlayerParty", size = 80, type = "struct Mon [1]" }
[types."struct Mon"]
kind = "struct"
size = 80
fields = [{ name = "box", off = 0, size = 80, type = "struct Box" }]
[types."struct Box"]
kind = "struct"
size = 80
fields = [{ name = "secure", off = 32, size = 48, type = "u32 [12]" }]
[types."struct Item"]
kind = "struct"
size = 12
fields = [
  { name = "name", off = 0, size = 3, type = "u8 [3]" },
  { name = "pocket", off = 3, size = 1, type = "u8" },
  { name = "fieldUseFunc", off = 4, size = 4, type = "void (*)(u8)" },
  { name = "battleUseFunc", off = 8, size = 4, type = "void (*)(u8)" },
]
"#;

    const SWEEP: &str = r#"
start = "town"
refuse = ["Refuse"]
mon = { species = 151, experience = 9, friendship = 1, moves = [1, 2, 3, 0], pp = [4, 5, 6, 0], effort = 7 }
set = { hp = 1 }
begin.bag = [{ keys = "start" }]
[[way]]
name = "field"
of = { field = ["Heal"] }
begin = "bag"
step = [{ keys = "a {use}" }, { keys = "b {mon}" }]
[[way.but]]
of = ["0x2-0x0-0x0"]
kept = true
second = true
set = { hp = 2 }
then = { asleep = 1 }
[[way]]
name = "plant"
of = { pocket = 4 }
begin = "bag"
step = [{ keys = "{use}" }]
[[way]]
name = "battle"
of = { battle = ["Heal"] }
begin = "bag"
step = [{ keys = "{use}" }]
"#;

    struct Rom(Vec<u8>);
    impl Memory for Rom {
        fn read8(&self, addr: u32) -> u8 {
            let at = addr.wrapping_sub(0x0800_0000) as usize;
            self.0.get(at).copied().unwrap_or(0)
        }
    }

    /// 1 is refused, 2 heals, 3 is a berry that heals, in battle too, and 4
    /// a berry that is refused. With no text table an item is called by the
    /// bytes of its name.
    fn rom() -> Rom {
        let mut rom = vec![0; 60];
        for (id, pocket, field, battle) in [
            (1, 1, 0x0800_0101u32, 0),
            (2, 1, 0x0800_0201, 0),
            (3, 4, 0x0800_0201, 0x0800_0201u32),
            (4, 4, 0x0800_0101, 0),
        ] {
            let at = 12 * id;
            rom[at] = id as u8;
            rom[at + 3] = pocket;
            rom[at + 4..at + 8].copy_from_slice(&field.to_le_bytes());
            rom[at + 8..at + 12].copy_from_slice(&battle.to_le_bytes());
        }
        Rom(rom)
    }

    fn routes(text: &str) -> Result<Vec<Route>, String> {
        let map = SourceMap::from_texts("00", &[MAP])?;
        let items: Items = toml::from_str(text).map_err(|e| e.to_string())?;
        items.routes(&map, &rom())
    }

    fn number(set: &BTreeMap<String, Value>, name: &str) -> u32 {
        match set[name] {
            Value::Number(n) => n,
            Value::Symbol(_) => panic!("{name} is a symbol"),
        }
    }

    #[test]
    fn an_item_is_used_by_each_way_that_lists_its_function() {
        let found = routes(SWEEP).unwrap();
        let names: Vec<_> = found.iter().map(Route::name).collect();
        let want = [
            "field-0x2-0x0-0x0",
            "field-0x3-0x0-0x0",
            "plant-0x3-0x0-0x0",
            "plant-0x4-0x0-0x0",
            "battle-0x3-0x0-0x0",
        ];
        assert_eq!(names, want);
        // What `begin` presses, and then USE: lower in a berry's menu, but
        // not in battle.
        let keys = |i: usize| [1, 2].map(|step| found[i].step[step].keys.as_str());
        assert_eq!(keys(0), ["start", "a a"]);
        assert_eq!(keys(1), ["start", "a down a"]);
        assert_eq!(keys(3), ["start", "down a"]);
        assert_eq!(keys(4), ["start", "a"]);
        // The first is used on the second Pokémon, by its `but`.
        let on = [0, 1].map(|i| found[i].step[3].keys.as_str());
        assert_eq!(on, ["b down a", "b a"]);
    }

    #[test]
    fn the_item_is_alone_in_its_pocket_and_gone_unless_it_is_kept() {
        let found = routes(SWEEP).unwrap();
        let first = |i: usize| &found[i].step[0].set;
        assert_eq!(number(first(0), "gBagPockets[0].itemSlots[0]"), 0x10002);
        assert_eq!(number(first(0), "gBagPockets[0].itemSlots[29]"), 0);
        assert_eq!(number(first(1), "gBagPosition.pocket"), 3);
        // The first is kept, by its `but`.
        assert_eq!(found[0].step[2].expect, ["gSpecialVar_ItemId == 2"]);
        let last = |i: usize| found[i].step.last().unwrap().expect.clone();
        assert_eq!(last(0), ["gBagPockets[0].itemSlots[0].itemId == 2"]);
        assert_eq!(last(1), ["gBagPockets[3].itemSlots[0].itemId == 0"]);
        let hp = [0, 1].map(|i| number(first(i), "hp"));
        assert_eq!(hp, [2, 1]);
        assert_eq!(number(&found[0].step[2].set, "asleep"), 1);
        assert!(found[1].step[2].set.is_empty());
    }

    #[test]
    fn the_lead_is_written_plain_with_its_checksum() {
        let found = routes(SWEEP).unwrap();
        let set = &found[0].step[0].set;
        assert_eq!(number(set, "0x02000020:u32"), 151);
        assert_eq!(number(set, "0x0200002c:u32"), 0x0002_0001);
        assert_eq!(number(set, "0x02000034:u32"), 0x0006_0504);
        let words = (0..12).map(|i| number(set, &format!("{:#010x}:u32", 0x0200_0020 + 4 * i)));
        let sum = words.fold(0, |sum, word| sum + (word & 0xffff) + (word >> 16));
        let checksum = number(set, "gPlayerParty[0].box.checksum");
        assert_eq!(checksum, sum & 0xffff);
    }

    #[test]
    fn a_function_no_way_lists_is_an_error_and_so_is_an_unknown_name() {
        let why = |text: &str| routes(text).err().unwrap();
        let unlisted = why(&SWEEP.replace("battle = [\"Heal\"]", "battle = [\"Throw\"]"));
        assert!(unlisted.contains("0 ways list Heal"), "{unlisted}");
        let unknown = why(&SWEEP.replace("of = [\"0x2", "of = [\"0x9"));
        assert!(unknown.contains("there is no 0x9"), "{unknown}");
    }
}
