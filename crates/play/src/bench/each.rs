//! The routes of a sweep that does one thing with each of a family of the
//! game's numbered things, such as Emerald's moves: one each, from the same
//! start, so that no failure hides another. A family is the names map's
//! (`[values]`), so none is left out unless the file says so, or a list.
use super::{
    Value,
    compare::{Action, Route},
};
use codegen::names::SourceMap;
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};

/// What stands for a thing's number in `set`, `until` and `expect`.
const ID: &str = "{id}";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Each {
    /// The routes' names begin with it.
    name: String,
    of: Family,
    /// Those the game has nothing for.
    #[serde(default)]
    none: Vec<String>,
    start: String,
    /// The prefixes of the game's cases that each begins with.
    #[serde(default)]
    before: Vec<String>,
    /// What the first step sets beside its own.
    #[serde(default)]
    set: BTreeMap<String, Value>,
    step: Vec<Action>,
    #[serde(default)]
    but: Vec<But>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Family {
    /// The map's, `MOVE` for `MOVE_TACKLE`, whose name here is `tackle`.
    Named(String),
    /// Names in the order of their numbers, from 0, where the map has none
    /// or not all.
    Listed(Vec<String>),
}

/// What is otherwise for some of them.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct But {
    of: Vec<String>,
    /// With a name this is one more route of each, `tackle-NAME`, and leaves
    /// the plain one as it was.
    #[serde(rename = "as")]
    also: Option<String>,
    start: Option<String>,
    before: Option<Vec<String>>,
    /// In place of all the steps.
    step: Option<Vec<Action>>,
    /// Over what every one sets.
    #[serde(default)]
    set: BTreeMap<String, Value>,
}

impl Each {
    /// Each of the family, by its name here and its number.
    fn things(&self, map: &SourceMap) -> Result<Vec<(String, u32)>, String> {
        let all: Vec<(String, u32)> = match &self.of {
            Family::Listed(names) => names.iter().cloned().zip(0..).collect(),
            Family::Named(family) => {
                let missing = || format!("{}: the names map has no values {family}", self.name);
                let values = map.values.get(family).ok_or_else(missing)?;
                let prefix = format!("{family}_");
                let plain = |name: &str| {
                    let name = name.strip_prefix(&prefix).unwrap_or(name);
                    name.to_lowercase().replace('_', "-")
                };
                let names = values.names.iter();
                names.map(|(name, id)| (plain(name), *id)).collect()
            }
        };
        let named = self
            .none
            .iter()
            .chain(self.but.iter().flat_map(|but| &but.of));
        for name in named {
            if !all.iter().any(|(n, _)| n == name) {
                return Err(format!("{}: there is no {name}", self.name));
            }
        }
        Ok(all
            .into_iter()
            .filter(|(name, _)| !self.none.contains(name))
            .collect())
    }

    fn route(&self, name: String, id: u32, buts: &[&But]) -> Route {
        let last = |pick: fn(&But) -> bool| buts.iter().rev().copied().find(|but| pick(but));
        let start = last(|b| b.start.is_some()).and_then(|b| b.start.as_ref());
        let before = last(|b| b.before.is_some()).and_then(|b| b.before.as_ref());
        let step = last(|b| b.step.is_some()).and_then(|b| b.step.as_ref());
        let mut step: Vec<Action> = step.unwrap_or(&self.step).clone();
        for set in [&self.set]
            .into_iter()
            .chain(buts.iter().map(|but| &but.set))
        {
            step[0].set.extend(set.clone());
        }
        for action in &mut step {
            for value in action.set.values_mut() {
                if matches!(value, Value::Symbol(name) if name == ID) {
                    *value = Value::Number(id);
                }
            }
            for text in action.until.iter_mut().chain(&mut action.expect) {
                *text = text.replace(ID, &id.to_string());
            }
        }
        let mut route = Route::new(name, start.unwrap_or(&self.start).clone(), step);
        route.before = before.unwrap_or(&self.before).clone();
        route
    }

    /// Every route, in the order of the things' numbers.
    pub(super) fn routes(&self, map: &SourceMap) -> Result<Vec<Route>, String> {
        let steps = self.but.iter().filter_map(|but| but.step.as_ref());
        if steps.chain([&self.step]).any(Vec::is_empty) {
            return Err(format!("{} needs steps", self.name));
        }
        let mut routes = Vec::new();
        for (thing, id) in self.things(map)? {
            let plain = format!("{}-{thing}", self.name);
            let (more, always): (Vec<&But>, Vec<&But>) = self
                .but
                .iter()
                .filter(|but| but.of.contains(&thing))
                .partition(|but| but.also.is_some());
            routes.push(self.route(plain.clone(), id, &always));
            for but in more {
                let mut buts = always.clone();
                buts.push(but);
                let name = format!("{plain}-{}", but.also.as_deref().unwrap_or_default());
                routes.push(self.route(name, id, &buts));
            }
        }
        let names: BTreeSet<_> = routes.iter().map(Route::name).collect();
        if names.len() != routes.len() {
            return Err(format!("{}: two routes have one name", self.name));
        }
        Ok(routes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use codegen::names::Values;

    fn map() -> SourceMap {
        let named = |(name, id): (&str, u32)| (name.to_string(), id);
        let names = [("M_NONE", 0), ("M_HIT", 1), ("M_BIG_HIT", 2)].map(named);
        let family = Values {
            names: names.into(),
            ..Values::default()
        };
        let mut map = SourceMap::default();
        map.values.insert("M".into(), family);
        map
    }

    const EACH: &str = r#"
        name = "m"
        of = "M"
        none = ["none"]
        start = "town"
        before = ["fight"]
        set = { move = "{id}", hp = 9 }
        step = [
          { keys = "a", until = "now == {id}" },
          { keys = "b", expect = ["last == {id}"] },
        ]
    "#;

    fn routes(text: &str) -> Result<Vec<Route>, String> {
        toml::from_str::<Each>(text)
            .map_err(|e| e.to_string())?
            .routes(&map())
    }

    fn set(route: &Route, name: &str) -> u32 {
        match route.step[0].set[name] {
            Value::Number(n) => n,
            Value::Symbol(_) => panic!("{name} is a symbol"),
        }
    }

    #[test]
    fn each_of_the_family_gets_its_own_route_with_its_number() {
        let found = routes(EACH).unwrap();
        let names: Vec<_> = found.iter().map(Route::name).collect();
        assert_eq!(names, ["m-hit", "m-big-hit"]);
        assert_eq!(set(&found[1], "move"), 2);
        assert_eq!(found[1].step[0].until.as_deref(), Some("now == 2"));
        assert_eq!(found[1].step[1].expect, ["last == 2"]);
        assert_eq!(found[1].before, ["fight"]);
    }

    #[test]
    fn a_but_changes_those_it_names_and_one_with_a_name_adds_a_route() {
        let text = format!(
            "{EACH}
            but = [
              {{ of = [\"hit\"], set = {{ hp = 1 }} }},
              {{ of = [\"hit\"], as = \"rain\", before = [], set = {{ rain = 1 }} }},
            ]"
        );
        let found = routes(&text).unwrap();
        let names: Vec<_> = found.iter().map(Route::name).collect();
        assert_eq!(names, ["m-hit", "m-hit-rain", "m-big-hit"]);
        let hp: Vec<_> = found.iter().map(|r| set(r, "hp")).collect();
        assert_eq!(hp, [1, 1, 9]);
        assert!(!found[0].step[0].set.contains_key("rain"));
        assert_eq!(set(&found[1], "rain"), 1);
        assert!(found[0].before == ["fight"] && found[1].before.is_empty());
    }

    #[test]
    fn a_listed_family_is_numbered_from_0() {
        let text = EACH.replace("\"M\"", "[\"none\", \"up\", \"down\"]");
        let found = routes(&text).unwrap();
        assert_eq!(found[1].name(), "m-down");
        assert_eq!(set(&found[1], "move"), 2);
    }

    #[test]
    fn a_name_the_family_lacks_is_an_error() {
        let text = EACH.replace("\"none\"", "\"nine\"");
        assert!(routes(&text).err().unwrap().contains("nine"));
    }
}
