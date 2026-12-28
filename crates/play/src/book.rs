//! A playthrough on disk, `out/play/NAME/`: where it started and each step
//! since, with its state, so any step can be gone back to, asked again or
//! played on from another way.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Deserialize)]
struct Games {
    game: Vec<GameEntry>,
}

/// A game of games.toml.
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GameEntry {
    pub name: String,
    rom: String,
    names: Option<String>,
    pub held_out: Option<String>,
    #[serde(default)]
    pub start: Vec<Start>,
}

#[derive(Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Start {
    pub name: String,
    pub save: Option<String>,
    pub state: Option<String>,
    #[serde(default)]
    pub keys: String,
    pub until: Option<String>,
    pub max: Option<usize>,
    pub then: Option<String>,
}

fn dir(variable: &str, under_home: &str) -> PathBuf {
    std::env::var_os(variable)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(under_home)
        })
}

/// A file under $GBAA_DATA.
pub fn data(path: &str) -> PathBuf {
    dir("GBAA_DATA", ".local/share/gbaa").join(path)
}

pub fn read(path: &Path) -> Result<Vec<u8>, String> {
    std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))
}

pub fn games() -> Vec<GameEntry> {
    let games: Games = toml::from_str(include_str!("../games.toml")).expect("games.toml");
    games.game
}

impl GameEntry {
    pub fn named(name: &str) -> Result<GameEntry, String> {
        let games = games();
        let names: Vec<&str> = games.iter().map(|game| game.name.as_str()).collect();
        let known = names.join(", ");
        games
            .into_iter()
            .find(|game| game.name == name)
            .ok_or_else(|| format!("no game {name:?}: crates/play/games.toml has {known}"))
    }

    pub fn rom(&self) -> PathBuf {
        dir("GBAA_ROMS", "ROMs/gba").join(&self.rom)
    }

    pub fn names(&self) -> Option<PathBuf> {
        Some(data("names").join(self.names.as_ref()?))
    }

    pub fn start(&self, name: &str) -> Result<Start, String> {
        if name == "reset" {
            return Ok(Start {
                name: String::from("reset"),
                ..Start::default()
            });
        }
        let names: Vec<&str> = self.start.iter().map(|start| start.name.as_str()).collect();
        let found = self.start.iter().find(|start| start.name == name);
        found.cloned().ok_or_else(|| {
            format!(
                "{} has no start {name:?}: it has reset {}",
                self.name,
                names.join(" ")
            )
        })
    }
}

/// One stretch of play.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Step {
    /// The step it goes on from; none for step 0, the start.
    pub from: Option<usize>,
    /// What was asked, as it was asked.
    pub keys: String,
    pub until: Option<String>,
    /// What was held, as `--input` takes it, and for how many frames.
    pub input: String,
    pub frames: usize,
    /// The last picture's hash, as `--hash` prints it.
    pub hash: String,
}

#[derive(Serialize, Deserialize)]
struct Head {
    game: String,
    start: String,
}

pub struct Book {
    dir: PathBuf,
    _lock: std::fs::File,
    pub game: GameEntry,
    pub start: Start,
}

fn write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    std::fs::write(path, bytes).map_err(|e| format!("{}: {e}", path.display()))
}

// Two simultaneous tool calls must never write the same step or pictures.
fn lock(dir: &Path) -> Result<std::fs::File, String> {
    let file = std::fs::File::options()
        .create(true)
        .append(true)
        .open(dir.join(".lock"))
        .map_err(|e| format!("{}: {e}", dir.display()))?;
    file.try_lock()
        .map_err(|e| format!("{} is busy: {e}", dir.display()))?;
    Ok(file)
}

impl Book {
    fn at(name: &str) -> Result<PathBuf, String> {
        let fits = |c: char| c.is_ascii_alphanumeric() || "-_".contains(c);
        if name.is_empty() || !name.chars().all(fits) {
            return Err(format!(
                "a playthrough's name is letters, digits, - and _, not {name:?}"
            ));
        }
        Ok(Path::new("out/play").join(name))
    }

    /// A new playthrough. One of this name must not be there yet.
    pub fn create(name: &str, game: GameEntry, start: Start) -> Result<Book, String> {
        let dir = Book::at(name)?;
        std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let _lock = lock(&dir)?;
        if dir.join("play.toml").exists() {
            return Err(format!(
                "the playthrough {name:?} is there already: go on with it, or pick another name"
            ));
        }

        Ok(Book {
            dir,
            game,
            start,
            _lock,
        })
    }

    /// The head is written last, with step 0, so a start that failed
    /// leaves the name free.
    pub fn open_for_play(&self) -> Result<(), String> {
        let head = Head {
            game: self.game.name.clone(),
            start: self.start.name.clone(),
        };
        let text = toml::to_string(&head).map_err(|e| e.to_string())?;
        write(&self.dir.join("play.toml"), text.as_bytes())
    }

    pub fn open(name: &str) -> Result<Book, String> {
        let dir = Book::at(name)?;
        let text = std::fs::read_to_string(dir.join("play.toml"))
            .map_err(|_| format!("there is no playthrough {name:?}: start one first"))?;
        let _lock = lock(&dir)?;
        let head: Head = toml::from_str(&text).map_err(|e| format!("{name}: {e}"))?;
        let game = GameEntry::named(&head.game)?;
        let start = game.start(&head.start)?;
        Ok(Book {
            dir,
            game,
            start,
            _lock,
        })
    }

    pub fn path(&self, step: usize, what: &str) -> PathBuf {
        self.dir.join(format!("{step}{what}"))
    }

    pub fn step(&self, n: usize) -> Result<Step, String> {
        let path = self.path(n, ".toml");
        let text = std::fs::read_to_string(&path).map_err(|_| {
            format!(
                "no step {n} in {}: its last is {}",
                self.dir.display(),
                self.last()
            )
        })?;
        toml::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))
    }

    /// The newest step's number.
    pub fn last(&self) -> usize {
        (0..)
            .take_while(|&n| self.path(n, ".toml").exists())
            .last()
            .unwrap_or(0)
    }

    pub fn state(&self, step: usize) -> Result<Vec<u8>, String> {
        self.step(step)?;
        read(&self.path(step, ".state"))
    }

    /// Keep a step under its number, the state before the record: a step
    /// that is listed can be loaded.
    pub fn keep(&self, n: usize, step: &Step, state: &[u8]) -> Result<(), String> {
        write(&self.path(n, ".state"), state)?;
        let text = toml::to_string(step).map_err(|e| e.to_string())?;
        write(&self.path(n, ".toml"), text.as_bytes())
    }

    /// The steps from the start to `n`, in order, with their numbers.
    pub fn way_to(&self, n: usize) -> Result<Vec<(usize, Step)>, String> {
        let mut way = Vec::new();
        let mut at = Some(n);
        while let Some(n) = at {
            let step = self.step(n)?;
            if step.from.is_some_and(|parent| parent >= n) || (n != 0 && step.from.is_none()) {
                return Err(format!("invalid parent for step {n}"));
            }
            at = step.from;
            way.push((n, step));
        }
        way.reverse();
        Ok(way)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_game_and_start_reads() {
        for game in games() {
            assert!(game.start("reset").is_ok());
            assert!(
                game.start("nowhere")
                    .is_err_and(|why| why.contains("reset"))
            );
            for start in &game.start {
                crate::keys::parse(&start.keys).unwrap();
                crate::keys::parse(start.then.as_deref().unwrap_or_default()).unwrap();
                assert!(
                    start.save.is_none() || start.state.is_none(),
                    "{}",
                    start.name
                );
            }
            assert!(
                game.held_out.is_none() || game.names.is_none(),
                "{} is held out: give it no names",
                game.name
            );
        }
    }

    #[test]
    fn a_playthroughs_name_stays_in_its_folder() {
        for bad in ["", "../x", "a/b", "a b", "."] {
            assert!(Book::at(bad).is_err(), "{bad}");
        }
        assert_eq!(Book::at("jump-1").unwrap(), Path::new("out/play/jump-1"));
    }
}
