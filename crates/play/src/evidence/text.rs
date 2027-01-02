//! The evidence as a folder of text files and pictures.

use super::look::{Marks, Owner};
use super::program::{NONE, Program};
use super::record::Record;
use super::sets::{Image, Set};
use super::shadow::Src;
use super::watch::{Graphics, Seen, To, When};
use super::{Part, Settings, draw, hardware};
use crate::sheet;
use codegen::names::SourceMap;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::path::Path;

/// Functions a file is about.
const NEIGHBOURS: usize = 40;
/// How far past a kind's first function its name still says something: the
/// code of a big one goes on for about this long.
const BESIDE: u32 = 0x4000;
/// Things listed before the rest are only counted.
const LISTED: usize = 6;
/// Pictures of a scene, on one sheet.
const SHOTS: usize = 6;
/// Written into the folder, so that only a folder of ours is emptied.
const README: &str = "README.md";
const TITLE: &str = "# What each function does while the game runs";

/// Empty the folder, if it is one that this made, or make it.
pub fn prepare(out: &Path) -> Result<(), String> {
    let fail = |e: std::io::Error| format!("{}: {e}", out.display());
    if out.is_dir() && fs::read_dir(out).map_err(fail)?.next().is_some() {
        let ours = fs::read_to_string(out.join(README));
        if !ours.is_ok_and(|text| text.starts_with(TITLE)) {
            return Err(format!(
                "{} has files that this command didn't write",
                out.display()
            ));
        }
        fs::remove_dir_all(out).map_err(fail)?;
    }
    for folder in ["functions", "pictures", "scenes", "sprites", "backgrounds"] {
        fs::create_dir_all(out.join(folder)).map_err(fail)?;
    }
    // At once, so that a run that is stopped leaves a folder of ours.
    fs::write(out.join(README), format!("{TITLE}\n")).map_err(fail)
}

pub struct Text<'a> {
    pub program: &'a Program,
    pub record: &'a Record,
    pub settings: &'a Settings,
    pub map: &'a SourceMap,
    pub out: &'a Path,
    /// Each kind's graphics in the ROM.
    pub sets: BTreeMap<u16, Set>,
    /// The pictures written, by what they show.
    pub pictures: RefCell<BTreeMap<(When, Marks), String>>,
}

/// `first, second, third and 4 more`.
fn list(all: impl IntoIterator<Item = String>) -> String {
    let all: Vec<String> = all.into_iter().collect();
    let more = all.len().saturating_sub(LISTED);
    let shown = all[..all.len() - more].join(", ");
    match more {
        0 => shown,
        n => format!("{shown} and {n} more"),
    }
}

/// The lists of a file's functions that are too long for it, whole.
struct Rest {
    /// The file they go in, beside the functions'.
    file: String,
    text: String,
    /// The last function that has one.
    last: Option<u32>,
}

impl Rest {
    fn new(file: String) -> Rest {
        Rest {
            file,
            text: String::new(),
            last: None,
        }
    }

    /// As [`list`], with a link to all of them if that leaves some out.
    fn list(&mut self, at: u32, what: &str, all: impl IntoIterator<Item = String>) -> String {
        let all: Vec<String> = all.into_iter().collect();
        let short = list(all.iter().cloned());
        if all.len() <= LISTED {
            return short;
        }
        if self.last.replace(at) != Some(at) {
            let _ = writeln!(self.text, "\n## {at:#010x}");
        }
        let _ = writeln!(self.text, "\n{what}:\n\n- {}", all.join("\n- "));
        format!("{short} ([all]({}#{at:#010x}))", self.file)
    }
}

fn counted(n: usize, one: &str) -> String {
    match n {
        1 => format!("1 {one}"),
        n => format!("{n} {one}s"),
    }
}

fn most<K: Copy + Ord>(counts: &BTreeMap<K, u64>) -> Vec<(K, u64)> {
    let mut all: Vec<(K, u64)> = counts.iter().map(|(k, n)| (*k, *n)).collect();
    all.sort_by_key(|(k, n)| (std::cmp::Reverse(*n), *k));
    all
}

/// Each look's sheet row and place, by `rows`, how many each has.
fn places(rows: &[usize]) -> Vec<(usize, usize)> {
    let each = rows.iter().enumerate();
    each.flat_map(|(row, n)| (0..*n).map(move |i| (row + 1, i + 1)))
        .collect()
}

impl Text<'_> {
    fn save(&self, file: &str, text: &str) -> Result<(), String> {
        let path = self.out.join(file);
        fs::write(&path, text).map_err(|e| format!("{}: {e}", path.display()))
    }

    fn function(&self, f: u16) -> String {
        if f == NONE {
            return "?".into();
        }
        let at = self.program.address(f);
        let named = self.map.functions.get(&(at | 1));
        let named = named.or_else(|| self.map.functions.get(&at));
        match named {
            Some(item) => format!("{at:#010x} ({})", item.name),
            None => format!("{at:#010x}"),
        }
    }

    /// Its parts, each with its number.
    fn parts(&self, scene: u32) -> impl Iterator<Item = (&Part, u32)> {
        let parts = &self.settings.scene;
        let last = parts.len().saturating_sub(1);
        let number = move |i: usize| scene >> (16 * (last - i)) & 0xffff;
        parts.iter().enumerate().map(move |(i, p)| (p, number(i)))
    }

    fn scene(&self, scene: u32) -> String {
        let all = self
            .parts(scene)
            .map(|(part, n)| match part.names.get(&n.to_string()) {
                Some(name) => format!("{} {n} ({name})", part.of),
                None => format!("{} {n}", part.of),
            });
        let all: Vec<String> = all.collect();
        match all.is_empty() {
            true => "the only scene".into(),
            false => all.join(" "),
        }
    }

    /// The name of its picture.
    fn scene_file(&self, scene: u32) -> String {
        let all: Vec<String> = self.parts(scene).map(|(_, n)| n.to_string()).collect();
        format!("scenes/scene-{}.png", all.join("-"))
    }

    fn when(&self, when: When) -> String {
        format!(
            "{} frame {}, {}",
            self.record.cases[usize::from(when.case)],
            when.frame,
            self.scene(when.scene)
        )
    }

    /// Functions from the innermost out, as far as says something.
    fn chain(&self, chain: &[u16]) -> String {
        let all = chain.iter().take(5).map(|f| self.function(*f));
        all.collect::<Vec<_>>().join(" < ")
    }

    /// Each kind of object by its first function.
    fn firsts(&self) -> BTreeMap<u16, Vec<u16>> {
        let mut out: BTreeMap<u16, Vec<u16>> = BTreeMap::new();
        let objects = self.settings.objects.as_ref();
        let Some(first) = objects.and_then(|o| o.first.as_ref()) else {
            return out;
        };
        for kind in 0..first.count {
            let word = self
                .program
                .word(first.table + first.stride * u32::from(kind));
            if let Some(f) = word.and_then(|at| self.program.starting(at & !1)) {
                out.entry(f).or_default().push(kind);
            }
        }
        out
    }

    /// Who counted the calls, for the README.
    fn counts(&self) -> String {
        let cases = self.record.cases.iter().zip(&self.record.counted);
        let (mut frames, mut stops) = (0, Vec::new());
        for (case, counted) in cases {
            let Some(counted) = counted else {
                return "The interpreter counted all calls: there was no lift to count on.".into();
            };
            frames += counted.frames;
            if let Some((n, why)) = &counted.stop {
                stops.push(format!("{case} at frame {n}: {why}"));
            }
        }
        let ran = self.record.seen.values().filter(|s| !s.scenes.is_empty());
        let (mut all, mut lifted, mut differ, mut apart) = (0, 0, 0, 0);
        for seen in ran {
            all += 1;
            lifted += usize::from(seen.lift > 0);
            differ += usize::from(seen.differs > 0);
            apart += seen.differs;
        }
        let stops = match stops.is_empty() {
            true => String::new(),
            false => format!(" It stopped counting in {}.", stops.join("; ")),
        };
        format!(
            "The lift counted the calls of {lifted} of the {all} functions that ran, in {frames} of \
             {} frames, and the interpreter the rest.{stops} The two differ for {}, in {} added up.",
            self.record.frames,
            counted(differ, "function"),
            counted(apart as usize, "frame")
        )
    }

    pub fn write(&self) -> Result<String, String> {
        let firsts = self.firsts();
        let all: Vec<u16> = (0..self.program.starts.len() as u16).collect();
        let mut index = String::new();
        for (i, group) in all.chunks(NEIGHBOURS).enumerate() {
            let (from, to) = (group[0], group[group.len() - 1]);
            let file = format!("functions/{i:03}-{:08x}.md", self.program.address(from));
            let ran = group.iter().filter(|f| self.record.ran(**f).is_some());
            let ran = ran.count();
            let mut rest = Rest::new(format!("{i:03}-{:08x}-all.md", self.program.address(from)));
            self.save(&file, &self.group(group, &firsts, &mut rest)?)?;
            if !rest.text.is_empty() {
                let title = "# The long lists of these functions, whole\n";
                let text = format!("{title}\nFor [their file](../{file}).\n{}", rest.text);
                self.save(&format!("functions/{}", rest.file), &text)?;
            }
            let _ = writeln!(
                index,
                "| [{:#010x} to {:#010x}]({file}) | {ran} of {} | {} |",
                self.program.address(from),
                self.program.address(to),
                group.len(),
                list(
                    group
                        .iter()
                        .filter_map(|f| firsts.get(f))
                        .flatten()
                        .map(u16::to_string)
                )
            );
        }
        self.scenes()?;
        let sprites = self.sprites(&firsts)?;
        let backgrounds = self.backgrounds()?;
        self.sets(&firsts)?;
        self.objects(&firsts)?;
        let ran = all.iter().filter(|f| self.record.ran(**f).is_some());
        let ran = ran.count();
        let pictured = self.record.pictures.len();
        let said = format!(
            "{ran} of {} functions ran in {} ({} frames), {pictured} have a picture; \
             {} kinds of object, {} scenes, {sprites} sprite sheets, {backgrounds} background sheets, \
             {} kinds' graphics from the ROM",
            all.len(),
            counted(self.record.cases.len(), "case"),
            self.record.frames,
            self.record.made.len(),
            self.record.scene_frames.len(),
            self.sets.len(),
        );
        let readme = format!(
            "{TITLE}\n\n\
             Made by `gbaa-play evidence`; docs/evidence.md in gbaa says how to read it. Don't edit.\n\n\
             {said}.\n\n\
             {}\n\n\
             Cases: {}.\n\n\
             - `functions/`: every function, 40 neighbours a file, listed below; \
             beside a file, `-all.md` has its lists of over {LISTED}, whole\n\
             - `scenes.md`: each scene, with pictures\n\
             - `objects.md`: each kind of object: who makes it, where, its sheet\n\
             - `sets.md`: kinds' graphics as the ROM has them, seen in a case or not\n\
             - `sprites.md`, `backgrounds.md`: the sheets, where each part is in the ROM and what loads it\n\n\
             | Functions | Ran | First functions of object kinds |\n|---|---|---|\n{index}",
            self.counts(),
            self.record.cases.join(", "),
        );
        self.save(README, &readme)?;
        Ok(format!("{said}: {}", self.out.display()))
    }

    fn group(
        &self,
        group: &[u16],
        firsts: &BTreeMap<u16, Vec<u16>>,
        rest: &mut Rest,
    ) -> Result<String, String> {
        let mut out = format!(
            "# Functions {:#010x} to {:#010x}\n",
            self.program.address(group[0]),
            self.program.address(group[group.len() - 1])
        );
        let mut never = String::new();
        for &f in group {
            match self.record.ran(f) {
                Some(seen) => out.push_str(&self.one(f, seen, firsts, rest)?),
                None => never.push_str(&self.never(f, firsts, rest)),
            }
        }
        if !never.is_empty() {
            out.push_str("\n## Never ran\n\nNo case ran these. What the ROM says of them:\n\n");
            out.push_str(&never);
        }
        Ok(out)
    }

    /// With where each one's graphics are.
    fn kinds(&self, kinds: &[u16]) -> String {
        list(kinds.iter().map(|kind| match self.sets.get(kind) {
            Some(set) => format!("{kind} (looks: ../{})", self.set_file(set)),
            None => kind.to_string(),
        }))
    }

    fn first_of(&self, f: u16, firsts: &BTreeMap<u16, Vec<u16>>) -> Option<String> {
        let kinds = self.kinds(firsts.get(&f)?);
        Some(format!("the first function of object kind {kinds}"))
    }

    fn one(
        &self,
        f: u16,
        seen: &Seen,
        firsts: &BTreeMap<u16, Vec<u16>>,
        rest: &mut Rest,
    ) -> Result<String, String> {
        let at = self.program.address(f);
        let mut out = format!("\n## {}\n\n", self.function(f));
        if let Some(first) = self.first_of(f, firsts) {
            let _ = writeln!(out, "- is {first}");
        }
        let frames: u32 = seen.scenes.values().map(|r| r.frames).sum();
        let calls: u64 = seen.scenes.values().map(|r| r.calls).sum();
        let _ = writeln!(
            out,
            "- first ran: {}. In all {} of {} frames, {:.1} calls in each",
            self.when(seen.first),
            frames,
            self.record.frames,
            calls as f64 / f64::from(frames.max(1))
        );
        let by = match seen.lift {
            0 => "the interpreter",
            n if n < calls => "the lift, and the interpreter for the rest",
            _ => "the lift",
        };
        let differs = match seen.differs {
            0 => String::new(),
            n => format!("; the two differ in {}", counted(n as usize, "frame")),
        };
        let _ = writeln!(out, "- calls counted by: {by}{differs}");
        // A scene's frames in all cases, most first.
        let mut scenes: BTreeMap<u32, (u64, BTreeSet<u16>)> = BTreeMap::new();
        for ((case, scene), runs) in &seen.scenes {
            let all = scenes.entry(*scene).or_default();
            all.0 += u64::from(runs.frames);
            all.1.insert(*case);
        }
        let counts = scenes.iter().map(|(scene, (n, _))| (*scene, *n)).collect();
        let shown = most(&counts).into_iter().map(|(scene, n)| {
            let of: u32 = self.record.scene_frames[&scene].values().sum();
            format!("{} in {n} of {of} frames", self.scene(scene))
        });
        let _ = writeln!(out, "- scenes: {}", rest.list(at, "Scenes", shown));
        let cases: BTreeSet<u16> = scenes
            .values()
            .flat_map(|(_, cases)| cases.clone())
            .collect();
        if cases.len() == self.record.cases.len() {
            out.push_str("- cases: all\n");
        } else {
            let names = cases
                .iter()
                .map(|c| self.record.cases[usize::from(*c)].clone());
            let _ = writeln!(out, "- cases: {}", rest.list(at, "Cases", names));
        }
        if seen.kinds.keys().any(Option::is_some) {
            let kinds = most(&seen.kinds).into_iter().map(|(kind, n)| match kind {
                Some(kind) => format!("kind {kind} ({n})"),
                None => format!("none ({n})"),
            });
            let _ = writeln!(
                out,
                "- objects it ran for, and calls: {}",
                rest.list(at, "Objects it ran for, and calls", kinds)
            );
        }
        if !seen.callers.is_empty() {
            let callers = most(&seen.callers).into_iter();
            let callers = callers.map(|(f, n)| format!("{} ({n})", self.function(f)));
            let _ = writeln!(
                out,
                "- callers seen: {}",
                rest.list(at, "Callers seen", callers)
            );
        }
        for (what, parts) in [
            ("touches", seen.own),
            ("has touched later, by what it leaves in RAM", seen.noted),
            (
                "touches through its calls",
                seen.through & !seen.own & !seen.noted,
            ),
        ] {
            if parts != 0 {
                let _ = writeln!(out, "- {what}: {}", hardware::names(parts).join(", "));
            }
        }
        if !seen.graphics.is_empty() {
            let mut near: Vec<(&Graphics, &u32)> = seen.graphics.iter().collect();
            near.sort_by_key(|(g, depth)| (**depth, **g));
            let least = *near[0].1;
            let how = match least {
                0 => "loads".to_string(),
                n => format!("loads, {} down", counted(n as usize, "call")),
            };
            let loads = near.iter().map(|(g, _)| self.graphics(g));
            let _ = writeln!(
                out,
                "- {how}: {}",
                rest.list(at, "Graphics it loads", loads)
            );
        }
        out.push_str(&self.picture(f)?);
        Ok(out)
    }

    fn graphics(&self, g: &Graphics) -> String {
        let packed = if g.packed { "unpacked " } else { "" };
        format!("{packed}{:#010x} to {}", g.rom, g.to.name())
    }

    fn picture(&self, f: u16) -> Result<String, String> {
        let Some(picture) = self.record.pictures.get(&f) else {
            let first = self.record.ran(f).map(|seen| seen.first.scene);
            let scene = first.filter(|scene| self.record.scenes.contains_key(scene));
            let scene = scene.map(|scene| self.scene_file(scene));
            let scene = scene.map_or(String::new(), |file| {
                format!("; the scene it first ran in: ![{file}](../{file})")
            });
            return Ok(format!(
                "- picture: none, as nothing it drew or ran for was seen on the screen{scene}\n"
            ));
        };
        let key = match picture.marks {
            Marks::Object(_) => picture.marks,
            // By what is marked: many functions have the same drawn.
            _ => {
                let same = self.record.pictures.values().find(|p| {
                    p.when == picture.when
                        && !matches!(p.marks, Marks::Object(_))
                        && p.boxes == picture.boxes
                });
                same.expect("itself").marks
            }
        };
        let mut written = self.pictures.borrow_mut();
        let case = &self.record.cases[usize::from(picture.when.case)];
        let file = match written.get(&(picture.when, key)) {
            Some(file) => file.clone(),
            None => {
                let base = format!("{case}-{}", picture.when.frame);
                let same = written.keys().filter(|(when, _)| *when == picture.when);
                let file = match same.count() {
                    0 => format!("{base}.png"),
                    n => format!("{base}-{}.png", n + 1),
                };
                let canvas = draw::screen(&picture.image, &picture.boxes);
                canvas.write(&self.out.join("pictures").join(&file))?;
                written.insert((picture.when, key), file.clone());
                file
            }
        };
        let marked = match picture.marks {
            Marks::Object(o) => format!("the object it ran for, kind {}", o.kind),
            Marks::Drawn(_) => "sprites drawn by it or what it called, for no object".into(),
            Marks::Background(_) => "background it had loaded or placed".into(),
        };
        let poor = match picture.quality {
            1 => "; the screen was fading, or off",
            2 => "; partly over the edge",
            _ => "",
        };
        Ok(format!(
            "- picture: ![{file}](../pictures/{file}) {}, marked: {marked}{poor}\n",
            self.when(picture.when)
        ))
    }

    fn never(&self, f: u16, firsts: &BTreeMap<u16, Vec<u16>>, rest: &mut Rest) -> String {
        let (own, mut said) = (self.program.address(f), Vec::new());
        if let Some(first) = self.first_of(f, firsts) {
            said.push(first);
        } else if let Some((first, kinds)) = firsts.range(..f).next_back() {
            let (at, kinds) = (self.program.address(*first), self.kinds(kinds));
            let past = self.program.address(f) - at;
            if past < BESIDE {
                said.push(format!(
                    "{past:#x} past the first function of kind {kinds}, {at:#010x}"
                ));
            }
        }
        if let Some(callers) = self.program.callers.get(&f) {
            let callers = callers.iter().filter(|c| **c != f && **c != NONE).map(|c| {
                let ran = if self.record.ran(*c).is_some() {
                    ", which ran"
                } else {
                    ""
                };
                format!("{}{ran}", self.function(*c))
            });
            let callers = rest.list(own, "Called by", callers);
            if !callers.is_empty() {
                said.push(format!("called by {callers}"));
            }
        }
        if let Some(pointers) = self.program.pointers.get(&f) {
            let pointers = rest.list(
                own,
                "Its address is at",
                pointers.iter().map(|at| format!("{at:#010x}")),
            );
            said.push(format!("its address is at {pointers}"));
        }
        // Past its callers, for where in the game to look.
        let known = |f: u16| self.record.ran(f).is_some() || firsts.contains_key(&f);
        if !firsts.contains_key(&f)
            && let Some((steps, found)) = self.program.nearest(f, known)
        {
            let found = rest.list(
                own,
                "Reached from",
                found.into_iter().map(|f| {
                    let what = match (self.first_of(f, firsts), self.record.ran(f)) {
                        (Some(first), None) => format!("{first}, which never ran"),
                        (Some(first), Some(_)) => format!("{first}, which ran"),
                        (None, _) => "which ran".into(),
                    };
                    format!("{} ({what})", self.function(f))
                }),
            );
            let steps = counted(steps, "step");
            said.push(format!("reached in {steps} from {found}"));
        }
        if said.is_empty() {
            said.push("nothing seen that uses it".into());
        }
        format!("- {}: {}\n", self.function(f), said.join("; "))
    }

    fn scenes(&self) -> Result<(), String> {
        let mut out = String::from(
            "# Scenes\n\nThe number over each picture is its frame in the case named below it.\n",
        );
        for (scene, cases) in &self.record.scene_frames {
            let cases: Vec<String> = cases
                .iter()
                .map(|(case, n)| format!("{} ({n} frames)", self.record.cases[usize::from(*case)]))
                .collect();
            let _ = writeln!(
                out,
                "\n## {}\n\n- cases: {}",
                self.scene(*scene),
                cases.join(", ")
            );
            let Some(shots) = self.record.scenes.get(scene) else {
                continue;
            };
            // One in a fade only where there is no other.
            let lit = shots.iter().any(|s| !s.fading);
            let shots: Vec<_> = shots.iter().filter(|s| !(lit && s.fading)).collect();
            let shown: Vec<_> = sheet::evenly(SHOTS, shots.len())
                .into_iter()
                .map(|i| shots[i - 1])
                .collect();
            let pictures: Vec<_> = shown
                .iter()
                .map(|s| (s.frame as usize, Box::new(*s.image)))
                .collect();
            let file = self.scene_file(*scene);
            sheet::write(&self.out.join(&file), &pictures)?;
            let from = shown.iter().map(|s| {
                let case = &self.record.cases[usize::from(s.case)];
                format!("{case} {}", s.frame)
            });
            let from = from.collect::<Vec<_>>().join(", ");
            let _ = writeln!(out, "- ![{file}]({file}) {from}");
        }
        self.save("scenes.md", &out)
    }

    /// Who loads the data at each address: the piece of graphics that holds
    /// it, and its requests.
    fn loaders(&self, to: To, src: Src) -> Option<(&Graphics, String)> {
        let key = Graphics {
            to,
            rom: src.rom,
            packed: src.packed(),
        };
        let found = if src.packed() {
            self.record.graphics.get_key_value(&key)
        } else {
            let before = self.record.graphics.range(..=key).rev().take(64);
            let mut before = before.take_while(|(g, _)| g.to == to);
            before.find(|(g, l)| !g.packed && src.rom < g.rom + l.bytes)
        };
        let (graphics, loaded) = found?;
        let chains = loaded.requests.iter().map(|chain| self.chain(chain));
        Some((graphics, chains.collect::<Vec<_>>().join("; or ")))
    }

    fn sprites(&self, firsts: &BTreeMap<u16, Vec<u16>>) -> Result<usize, String> {
        let mut out = String::from(
            "# Sprites\n\nEach sheet has every way a kind of object looked whole on the screen, \
             by row and place, with where its tiles are in the ROM. \
             Then what loads them: functions, each called by the next.\n",
        );
        let first = |kind: u16| {
            let f = firsts.iter().find(|(_, kinds)| kinds.contains(&kind));
            f.map_or(String::new(), |(f, _)| {
                format!(", first function {}", self.function(*f))
            })
        };
        for (owner, looks) in &self.record.looks {
            let (title, file) = match owner {
                Owner::Kind(kind) => (
                    format!("Object kind {kind}{}", first(*kind)),
                    format!("sprites/kind-{kind:03}.png"),
                ),
                Owner::Function(f) => (
                    format!("Drawn by {} for no object", self.function(*f)),
                    format!("sprites/by-{:08x}.png", self.program.address(*f)),
                ),
            };
            let shown: Vec<_> = looks.values().collect();
            let images: Vec<&Image> = shown.iter().map(|l| &l.image).collect();
            let (canvas, rows) = draw::looks(&images);
            canvas.write(&self.out.join(&file))?;
            let _ = writeln!(out, "\n## {title}\n\n![{file}]({file})\n");
            let mut loaders: BTreeMap<String, BTreeSet<u32>> = BTreeMap::new();
            for ((row, place), look) in places(&rows).into_iter().zip(&shown) {
                let known = look.from.iter().filter(|src| src.known());
                for src in known.clone() {
                    if let Some((g, chains)) = self.loaders(To::Sprites, *src) {
                        loaders.entry(chains).or_default().insert(g.rom);
                    }
                }
                let from = list(known.map(|src| match src.at {
                    0 => format!("{:#010x}", src.rom),
                    at => format!("unpacked {:#010x}+{:#x}", src.rom, at - 1),
                }));
                let from = if from.is_empty() {
                    "not seen copied from the ROM".into()
                } else {
                    from
                };
                let _ = writeln!(
                    out,
                    "- row {row}, {place}: {from}; {}",
                    self.when(look.first)
                );
            }
            for (chains, from) in loaders {
                let from = list(from.iter().map(|rom| format!("{rom:#010x}")));
                let _ = writeln!(out, "- loaded by {chains}: {from}");
            }
        }
        self.save("sprites.md", &out)?;
        Ok(self.record.looks.len())
    }

    /// The name of its picture.
    fn set_file(&self, set: &Set) -> String {
        format!("sprites/set-{:08x}.png", set.at)
    }

    fn sets(&self, firsts: &BTreeMap<u16, Vec<u16>>) -> Result<(), String> {
        let mut out = String::from(
            "# Kinds' graphics in the ROM\n\nEvery frame that the set of each kind lists, \
             put together from the ROM. No case needs to have shown them.\n",
        );
        for (kind, set) in &self.sets {
            let file = self.set_file(set);
            let path = self.out.join(&file);
            // Kinds may share one.
            if !path.exists() {
                let images: Vec<&Image> = set.frames.iter().collect();
                draw::looks(&images).0.write(&path)?;
            }
            let first = firsts.iter().find(|(_, kinds)| kinds.contains(kind));
            let first = first.map_or(String::new(), |(f, _)| {
                format!(", first function {}", self.function(*f))
            });
            let made = match self.record.made.contains_key(kind) {
                true => "a case made one",
                false => "no case made one",
            };
            let strays = match set.strays {
                0 => String::new(),
                n => format!(" ({n} more listed can't be read)"),
            };
            let _ = writeln!(
                out,
                "\n## Object kind {kind}{first}\n\n- ![{file}]({file})\n- {}{strays} of set {:#010x}, tiles at {:#010x}; {made}",
                counted(set.frames.len(), "frame"),
                set.at,
                set.tiles_at
            );
        }
        self.save("sets.md", &out)
    }

    fn backgrounds(&self) -> Result<usize, String> {
        let mut out = String::from(
            "# Backgrounds\n\nEach sheet has the tiles of one piece of data, in its order, 32 across. \
             A dark one was not seen on the screen. \
             Then what loads it: functions, each called by the next.\n",
        );
        // By the packed data's address, or the copy's that holds the tile.
        let mut sheets: BTreeMap<(u32, bool), Vec<(usize, &super::look::Tile)>> = BTreeMap::new();
        for (src, tile) in &self.record.tiles {
            let (rom, at) = match src.packed() {
                true => (src.rom, src.at - 1),
                false => match self.loaders(To::Background, *src) {
                    Some((g, _)) => (g.rom, src.rom - g.rom),
                    None => (src.rom, 0),
                },
            };
            let sheet = sheets.entry((rom, src.packed())).or_default();
            sheet.push((at as usize / 32, tile));
        }
        for ((rom, packed), tiles) in &sheets {
            let file = format!("backgrounds/{rom:08x}.png");
            draw::tiles(tiles).write(&self.out.join(&file))?;
            let src = Src {
                rom: *rom,
                at: u32::from(*packed),
            };
            let kind = if *packed { "packed" } else { "plain" };
            let _ = writeln!(
                out,
                "\n## {rom:#010x}, {kind}, {} seen\n\n![{file}]({file})\n",
                counted(tiles.len(), "tile")
            );
            if let Some((g, chains)) = self.loaders(To::Background, src) {
                let loaded = &self.record.graphics[g];
                let _ = writeln!(
                    out,
                    "- {} bytes, first {}\n- loaded by {chains}",
                    loaded.bytes,
                    self.when(loaded.first)
                );
            }
        }
        out.push_str("\n## Other data\n\nWhat got to the backgrounds' memory and isn't a sheet above: maps, and tiles not seen.\n\n");
        for (g, loaded) in &self.record.graphics {
            if g.to == To::Background && !sheets.contains_key(&(g.rom, g.packed)) {
                let (_, chains) = self
                    .loaders(
                        g.to,
                        Src {
                            rom: g.rom,
                            at: u32::from(g.packed),
                        },
                    )
                    .expect("itself");
                let _ = writeln!(
                    out,
                    "- {}, {} bytes, first {}; loaded by {chains}",
                    self.graphics(g),
                    loaded.bytes,
                    self.when(loaded.first)
                );
            }
        }
        self.save("backgrounds.md", &out)?;
        Ok(sheets.len())
    }

    fn objects(&self, firsts: &BTreeMap<u16, Vec<u16>>) -> Result<(), String> {
        let mut out = String::from("# Kinds of object\n");
        let mut kinds: BTreeMap<u16, Option<u16>> =
            self.record.made.keys().map(|k| (*k, None)).collect();
        for (f, of) in firsts {
            kinds.extend(of.iter().map(|k| (*k, Some(*f))));
        }
        let mut never = Vec::new();
        for (kind, first) in kinds {
            let first = first.map_or("not in the table".into(), |f| self.function(f));
            let Some(made) = self.record.made.get(&kind) else {
                let set = self.sets.get(&kind).map(|set| self.set_file(set));
                let set = set.map_or(String::new(), |file| format!(", ![{file}]({file})"));
                never.push(format!("- {kind}: {first}{set}\n"));
                continue;
            };
            let _ = writeln!(
                out,
                "\n## Kind {kind}\n\n- first function: {first}\n- made {}, first {}",
                counted(made.times as usize, "time"),
                self.when(made.first)
            );
            let by = made.by.iter().map(|((chain, maker), n)| {
                let maker = maker.map_or("no object".into(), |k| format!("kind {k}"));
                format!("{} for {maker} ({n})", self.chain(chain))
            });
            let _ = writeln!(out, "- made by: {}", list(by));
            if let Some(set) = self.sets.get(&kind) {
                let file = self.set_file(set);
                let _ = writeln!(out, "- ![all its frames]({file}) where from: sets.md");
            }
            if self.record.looks.contains_key(&Owner::Kind(kind)) {
                let _ = writeln!(
                    out,
                    "- ![sprites](sprites/kind-{kind:03}.png) where from: sprites.md"
                );
            }
        }
        let _ = writeln!(
            out,
            "\n## Never made\n\nBy their first function:\n\n{}",
            never.concat()
        );
        self.save("objects.md", &out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_list_ends_in_a_count() {
        let all = |n: usize| list((0..n).map(|i| i.to_string()));
        assert_eq!(all(0), "");
        assert_eq!(all(6), "0, 1, 2, 3, 4, 5");
        assert_eq!(all(8), "0, 1, 2, 3, 4, 5 and 2 more");
    }

    #[test]
    fn a_list_cut_short_links_to_all_of_it() {
        let mut rest = Rest::new("x-all.md".into());
        let all = |n: usize| (0..n).map(|i| i.to_string());
        assert_eq!(rest.list(1, "Few", all(6)), "0, 1, 2, 3, 4, 5");
        assert_eq!(rest.text, "");
        let short = rest.list(0x0800_0100, "Scenes", all(8));
        assert_eq!(
            short,
            "0, 1, 2, 3, 4, 5 and 2 more ([all](x-all.md#0x08000100))"
        );
        rest.list(0x0800_0100, "Callers", all(7));
        assert_eq!(rest.text.matches("## 0x08000100").count(), 1);
        assert!(rest.text.contains("Scenes:\n\n- 0\n- 1\n") && rest.text.contains("- 7\n"));
    }

    #[test]
    fn only_a_folder_of_evidence_is_emptied() {
        let root = std::env::temp_dir().join(format!("gbaa-evidence-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        prepare(&root).unwrap();
        fs::write(root.join("functions/old.md"), "").unwrap();
        prepare(&root).unwrap();
        assert!(!root.join("functions/old.md").exists());
        fs::write(root.join(README), "mine").unwrap();
        assert!(prepare(&root).is_err());
        assert!(root.join(README).exists());
        fs::remove_dir_all(root).unwrap();
    }
}
