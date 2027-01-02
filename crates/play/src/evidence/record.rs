//! What all the cases showed, joined.

use super::look::{Look, Looks, Owner, Picture, Shot, Tile};
use super::shadow::Src;
use super::watch::{Graphics, Loaded, Made, Recorder, Seen};
use crate::bench::compare::Counted;
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

/// Functions kept of those that asked for a piece of graphics.
const REQUESTS: usize = 4;

/// One case's, without what only the run needed.
pub struct Case {
    frames: u32,
    seen: HashMap<u16, Seen>,
    graphics: BTreeMap<Graphics, Loaded>,
    made: BTreeMap<u16, Made>,
    looks: Looks,
}

impl Case {
    pub fn new(recorder: Recorder, looks: Looks) -> Case {
        Case {
            frames: recorder.now.frame,
            seen: recorder.seen,
            graphics: recorder.graphics,
            made: recorder.made,
            looks,
        }
    }
}

#[derive(Default)]
pub struct Record {
    pub cases: Vec<String>,
    /// How far the lift counted in each.
    pub counted: Vec<Option<Counted>>,
    pub frames: u32,
    /// Functions by their place in address order.
    pub seen: BTreeMap<u16, Seen>,
    pub graphics: BTreeMap<Graphics, Loaded>,
    pub made: BTreeMap<u16, Made>,
    pub pictures: BTreeMap<u16, Arc<Picture>>,
    pub looks: BTreeMap<Owner, BTreeMap<Vec<Src>, Look>>,
    pub tiles: BTreeMap<Src, Tile>,
    pub scenes: BTreeMap<u32, Vec<Shot>>,
    /// Frames by scene and case.
    pub scene_frames: BTreeMap<u32, BTreeMap<u16, u32>>,
}

impl Record {
    /// Join the next case, in their order, so the first to show a thing is
    /// kept.
    pub fn add(&mut self, name: &str, case: Case, counted: Option<Counted>) {
        let number = self.cases.len() as u16;
        self.cases.push(name.to_string());
        self.counted.push(counted);
        self.frames += case.frames;
        for (f, seen) in case.seen {
            match self.seen.entry(f) {
                std::collections::btree_map::Entry::Vacant(e) => {
                    e.insert(seen);
                }
                std::collections::btree_map::Entry::Occupied(mut e) => e.get_mut().join(seen),
            }
        }
        for (graphics, loaded) in case.graphics {
            let all = self.graphics.entry(graphics).or_insert_with(|| Loaded {
                first: loaded.first,
                ..Loaded::default()
            });
            all.bytes = all.bytes.max(loaded.bytes);
            all.times += loaded.times;
            for request in loaded.requests {
                if all.requests.len() < REQUESTS && !all.requests.contains(&request) {
                    all.requests.push(request);
                }
            }
        }
        for (kind, made) in case.made {
            let all = self.made.entry(kind).or_insert_with(|| Made {
                first: made.first,
                ..Made::default()
            });
            all.times += made.times;
            for (by, n) in made.by {
                *all.by.entry(by).or_default() += n;
            }
        }
        for (f, picture) in case.looks.pictures {
            let had = self.pictures.get(&f).map_or(0, |p| p.quality);
            if picture.quality > had {
                self.pictures.insert(f, picture);
            }
        }
        for (owner, looks) in case.looks.looks {
            let all = self.looks.entry(owner).or_default();
            for (from, look) in looks {
                match all.get(&from) {
                    Some(had) if had.clear || !look.clear => {}
                    _ => drop(all.insert(from, look)),
                }
            }
        }
        for (src, tile) in case.looks.tiles {
            match self.tiles.get(&src) {
                Some(had) if had.clear || !tile.clear => {}
                _ => drop(self.tiles.insert(src, tile)),
            }
        }
        for (scene, shots) in case.looks.scenes {
            // Cases start alike, and a scene may stand still.
            let all = self.scenes.entry(scene).or_default();
            for shot in shots {
                if !all.iter().any(|had| had.image == shot.image) {
                    all.push(shot);
                }
            }
        }
        for (scene, n) in case.looks.scene_frames {
            self.scene_frames
                .entry(scene)
                .or_default()
                .insert(number, n);
        }
    }

    /// The functions that started, and not only others' places.
    pub fn ran(&self, f: u16) -> Option<&Seen> {
        self.seen.get(&f).filter(|seen| !seen.scenes.is_empty())
    }
}

impl Seen {
    fn join(&mut self, other: Seen) {
        if self.scenes.is_empty() {
            self.first = other.first;
        }
        self.scenes.extend(other.scenes);
        for (kind, n) in other.kinds {
            *self.kinds.entry(kind).or_default() += n;
        }
        for (f, n) in other.callers {
            *self.callers.entry(f).or_default() += n;
        }
        self.lift += other.lift;
        self.differs += other.differs;
        self.own |= other.own;
        self.noted |= other.noted;
        self.through |= other.through;
        for (graphics, depth) in other.graphics {
            let near = self.graphics.entry(graphics).or_insert(u32::MAX);
            *near = (*near).min(depth);
        }
    }
}
