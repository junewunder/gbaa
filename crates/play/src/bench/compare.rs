//! Compare every frame of the stock lift, its picture, its sound and its
//! save chip, with route-check's native-timing interpreter. Drive both from the
//! ROM even after a difference or stop.
//! Each case is a file of its own in the game's folder under [`CASES`]; one that is known to
//! fail says where ([`Known`]), and is an error once that changes.
use super::{
    Value,
    build::{self, Failed},
    coverage::{Coverage, Named, Ran},
    edit,
    lost::Lost,
    ram::{self, Ram, Stacks},
    runner::{self, Runner},
};
use crate::{
    book::{self, GameEntry},
    expr::{Condition, Place},
    game::{self, Sound},
    keys, sheet,
};
use codegen::names::SourceMap;
use native_record::nowhere::Nowhere;
use native_record::stop::{Stop, Why};
use runtime::{
    platform::{Frame, HEIGHT, WIDTH},
    save::Kind,
};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    thread,
};

const OUT: &str = "out/compare-lift";
/// A folder of cases for each game, by its name in games.toml.
const CASES: &str = "crates/play/cases";
/// The steps cases share, if they do. No case can take this name: it has a `_`.
const SHARED: &str = "_shared.toml";

struct Suite {
    prefix: HashMap<String, Vec<Action>>,
    case: Vec<Route>,
}
#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Shared {
    prefix: HashMap<String, Vec<Action>>,
}
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Route {
    /// The file's name.
    #[serde(skip)]
    name: String,
    start: String,
    #[serde(default)]
    pub(super) before: Vec<String>,
    known: Option<Known>,
    known_sound: Option<KnownSound>,
    known_ram: Option<KnownPart>,
    pub(super) step: Vec<Action>,
    /// Whether it is one of those that walk about, if there is a way to.
    #[serde(skip)]
    pub(super) walks: bool,
}

/// How a case is known to fail: a wrong picture, a stop, or a wrong
/// picture and a stop after it.
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Known {
    /// The first frame that differs. Without it, none does.
    differs: Option<usize>,
    /// Where the lift stops. Without it, it doesn't.
    stop: Option<KnownStop>,
    /// One sentence on the cause.
    cause: String,
}
/// Where a case's sound, or its RAM, is known to go wrong, whatever its
/// picture does.
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct KnownPart {
    /// The first frame whose RAM differs.
    differs: usize,
    /// One sentence on the cause.
    cause: String,
}
/// How a case's sound is known to differ: another fault may start in the same
/// frame, or come later.
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct KnownSound {
    /// The first frame that differs, and in what, as the case says it.
    differs: usize,
    how: String,
    /// All the frames that do.
    frames: usize,
    cause: String,
}
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct KnownStop {
    frame: usize,
    /// The function the lift stops in, or the missing one it calls.
    function: String,
}

impl Route {
    /// One that no file holds.
    pub(super) fn new(name: String, start: String, step: Vec<Action>) -> Self {
        Self {
            name,
            start,
            before: Vec::new(),
            known: None,
            known_sound: None,
            known_ram: None,
            step,
            walks: false,
        }
    }

    pub(super) fn name(&self) -> &str {
        &self.name
    }

    /// How many of its steps should move something.
    pub(super) fn moves(&self) -> usize {
        self.step.iter().filter(|a| a.moves.is_some()).count()
    }
}

fn read<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T, String> {
    let text = fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    toml::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))
}

impl Shared {
    /// The steps the cases in `dir` share, if they do.
    fn load(dir: &Path) -> Result<Self, String> {
        let shared = dir.join(SHARED);
        match shared.is_file() {
            true => read(&shared),
            false => Ok(Self::default()),
        }
    }
}

impl Suite {
    /// Every case in `dir`, by name.
    fn load(dir: &Path, entry: &GameEntry) -> Result<Self, String> {
        let Shared { prefix } = Shared::load(dir)?;
        let mut case = Vec::new();
        for file in fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))? {
            let path = file.map_err(|e| e.to_string())?.path();
            if path.extension().is_none_or(|e| e != "toml") || path.ends_with(SHARED) {
                continue;
            }
            let fail = |why: String| format!("{}: {why}", path.display());
            let mut route: Route = read(&path)?;
            route.name = path.file_stem().unwrap().to_string_lossy().into_owned();
            let fits = |c: char| c.is_ascii_alphanumeric() || c == '-';
            if !route.name.chars().all(fits) {
                return Err(fail("a case's name is letters, digits and -".into()));
            }
            if entry.start(&route.start).map_err(fail)?.state.is_some() {
                return Err(fail(format!(
                    "a lift can't start from a state, as {} does",
                    route.start
                )));
            }
            if let Some(name) = route.before.iter().find(|n| !prefix.contains_key(*n)) {
                return Err(fail(format!("no prefix {name} in {SHARED}")));
            }
            if let Some(known) = &route.known
                && (known.differs.is_none() && known.stop.is_none()
                    || known.cause.trim().is_empty())
            {
                return Err(fail(
                    "a known failure needs `differs` or `stop`, and its cause".into(),
                ));
            }
            let sound = route.known_sound.as_ref().map(|k| &k.cause);
            let ram = route.known_ram.as_ref().map(|k| &k.cause);
            if sound.into_iter().chain(ram).any(|c| c.trim().is_empty()) {
                return Err(fail(
                    "a known failure of sound or RAM needs its cause".into(),
                ));
            }
            case.push(route);
        }
        case.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(Self { prefix, case })
    }
}

#[derive(Debug, PartialEq)]
enum Verdict {
    Pass,
    Known,
    /// Known to fail, and by its sound alone.
    KnownSound,
    /// Not what the case's file says, and how.
    Unexpected(String),
}

/// What went wrong in a run, against the case's mark. The first differing
/// frame and the stop are two events: each must be as marked.
fn judge(known: Option<&Known>, first: Option<usize>, stop: Option<&Stopped>) -> Verdict {
    let Some(frame) = first.or(stop.map(|s| s.frame)) else {
        return match known {
            None => Verdict::Pass,
            Some(_) => Verdict::Unexpected("passes now: take out its [known]".into()),
        };
    };
    let Some(known) = known else {
        return Verdict::Unexpected("not marked as a known failure".into());
    };
    // A stop with no function to name (the time limit, a killed process)
    // never matches a mark.
    let same_stop = match (stop, &known.stop) {
        (None, None) => true,
        (Some(s), Some(k)) => {
            s.frame == k.frame && s.function.as_deref() == Some(k.function.as_str())
        }
        _ => false,
    };
    if first == known.differs && same_stop {
        return Verdict::Known;
    }
    let show = |first: Option<usize>, stop: Option<(usize, &str)>| {
        let differs = first.map(|n| format!("differs at frame {n}"));
        let stops = stop.map(|(n, f)| format!("stops at frame {n} in {f}"));
        let events: Vec<_> = differs.into_iter().chain(stops).collect();
        events.join(" and ")
    };
    let was = known.stop.as_ref().map(|k| (k.frame, k.function.as_str()));
    let now = stop.map(|s| {
        let function = s.function.as_deref().unwrap_or("no known function");
        (s.frame, function)
    });
    let marked = known.differs.or(was.map(|(n, _)| n));
    Verdict::Unexpected(format!(
        "fails {}: {}, but its [known] says {}",
        match Some(frame).cmp(&marked) {
            std::cmp::Ordering::Less => "earlier",
            std::cmp::Ordering::Equal => "differently",
            std::cmp::Ordering::Greater => "later",
        },
        show(first, now),
        show(known.differs, was)
    ))
}

/// The sound's own result, against its own mark: what differed first, and how.
fn judge_sound(known: Option<&KnownSound>, sound: &Differs, how: &str) -> Verdict {
    let show = |first: usize, frames: usize, how: &str| {
        format!("at frame {first}, in {frames} frames in all, first {how}")
    };
    let now = sound.first.map(|first| show(first, sound.frames, how));
    let marked = known.map(|k| show(k.differs, k.frames, &k.how));
    match (marked, now) {
        (None, None) => Verdict::Pass,
        (Some(marked), Some(now)) if marked == now => Verdict::Known,
        (None, Some(now)) => Verdict::Unexpected(format!(
            "sound differs {now}, not marked as a known failure"
        )),
        (Some(_), None) => {
            Verdict::Unexpected("sound passes now: take out its [known_sound]".into())
        }
        (Some(marked), Some(now)) => Verdict::Unexpected(format!(
            "sound differs {now}, but its [known_sound] says {marked}"
        )),
    }
}

/// The RAM's own result: the first byte that is wrong, and how, or how one of
/// the runs with junk went another way.
fn judge_ram(known: Option<&KnownPart>, wrong: Option<&(usize, String)>) -> Verdict {
    match (known.map(|k| k.differs), wrong) {
        (None, None) => Verdict::Pass,
        (Some(marked), Some((now, _))) if marked == *now => Verdict::Known,
        (None, Some((_, why))) => Verdict::Unexpected(format!("RAM: {why}")),
        (Some(_), None) => Verdict::Unexpected("RAM passes now: take out its [known_ram]".into()),
        (Some(marked), Some((_, why))) => {
            Verdict::Unexpected(format!("RAM: {why}, but its [known_ram] says {marked}"))
        }
    }
}

impl Verdict {
    /// This, and its RAM's.
    fn with_ram(self, ram: Verdict) -> Verdict {
        match (self, ram) {
            (Self::Unexpected(a), Self::Unexpected(b)) => Self::Unexpected(format!("{a}; {b}")),
            (Self::Unexpected(why), _) | (_, Self::Unexpected(why)) => Self::Unexpected(why),
            (rest, Self::Pass) => rest,
            _ => Self::Known,
        }
    }

    /// A case's verdict, from its picture's (and stop's) and its sound's.
    fn with_sound(self, sound: Verdict) -> Verdict {
        match (self, sound) {
            (Self::Unexpected(a), Self::Unexpected(b)) => Self::Unexpected(format!("{a}; {b}")),
            (Self::Unexpected(why), _) | (_, Self::Unexpected(why)) => Self::Unexpected(why),
            (Self::Pass, Self::Pass) => Self::Pass,
            (Self::Pass, _) => Self::KnownSound,
            _ => Self::Known,
        }
    }

    /// And its save chip's.
    fn with_chip(self, chip: Verdict) -> Verdict {
        match (self, chip) {
            (Self::Unexpected(a), Self::Unexpected(b)) => Self::Unexpected(format!("{a}; {b}")),
            (_, Self::Unexpected(why)) => Self::Unexpected(why),
            (other, _) => other,
        }
    }
}

/// The save chip's own result. None is known to differ, so it has no mark.
fn judge_chip(first: Option<usize>) -> Verdict {
    first.map_or(Verdict::Pass, |now| {
        Verdict::Unexpected(format!("save chip differs at frame {now}"))
    })
}

/// A place on the save chip, as a case writes it: `0x01010`.
fn chip_place(text: &str) -> Result<usize, String> {
    text.strip_prefix("0x")
        .and_then(|hex| usize::from_str_radix(hex, 16).ok())
        .ok_or_else(|| format!("bad place on the save chip {text:?}: write it as 0x01010"))
}

/// What differs on the two save chips, by 4 KB sector.
fn chip_difference(lift: &[u8], rom: &[u8]) -> Option<String> {
    let differing = |(_, (a, b)): &(usize, (&u8, &u8))| a != b;
    let mut all = lift.iter().zip(rom).enumerate().filter(differing);
    let (first, (a, b)) = all.next()?;
    let mut sectors = vec![first >> 12];
    let mut bytes = 1;
    for (i, _) in all {
        bytes += 1;
        if sectors.last() != Some(&(i >> 12)) {
            sectors.push(i >> 12);
        }
    }
    Some(format!(
        "{bytes} bytes in sectors {sectors:?}, first {first:#07x}: lift {a:#04x}, ROM {b:#04x}"
    ))
}

/// The run's last line, and all of it with `--score`.
#[derive(Default)]
struct Score {
    pass: usize,
    known: usize,
    /// Those of `known` whose sound alone is wrong.
    sound: usize,
    unexpected: usize,
}

impl Score {
    fn add(&mut self, verdict: &Verdict) {
        self.sound += usize::from(*verdict == Verdict::KnownSound);
        *match verdict {
            Verdict::Pass => &mut self.pass,
            Verdict::Known | Verdict::KnownSound => &mut self.known,
            Verdict::Unexpected(_) => &mut self.unexpected,
        } += 1;
    }
    fn line(&self) -> String {
        let unexpected = match self.unexpected {
            0 => String::new(),
            n => format!("{n} unexpected, "),
        };
        let sound = match self.sound {
            0 => String::new(),
            n => format!(" ({n} of sound alone)"),
        };
        format!(
            "compare-lift: {} passing, {} known failures{sound}, {unexpected}{} total",
            self.pass,
            self.known,
            self.pass + self.known + self.unexpected
        )
    }
}
#[derive(Clone, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub(super) struct Action {
    pub(super) keys: String,
    pub(super) until: Option<String>,
    pub(super) max: Option<usize>,
    pub(super) set: BTreeMap<String, Value>,
    /// Bytes of the save chip to change, by their place in a `.sav`, in hex.
    pub(super) chip: BTreeMap<String, u8>,
    pub(super) expect: Vec<String>,
    pub(super) read: Vec<String>,
    /// Leave the step out if all of these hold on the ROM.
    pub(super) unless: Vec<String>,
    /// A variable that should change on the ROM over the step. If it
    /// doesn't, the route goes on, and [`Outcome::still`] has the keys.
    pub(super) moves: Option<String>,
}

#[derive(Debug, PartialEq)]
struct Difference {
    pixels: usize,
    left: usize,
    top: usize,
    right: usize,
    bottom: usize,
}
fn difference(a: &Frame, b: &Frame) -> Option<Difference> {
    if a == b {
        return None;
    }
    let mut d = Difference {
        pixels: 0,
        left: WIDTH,
        top: HEIGHT,
        right: 0,
        bottom: 0,
    };
    for (i, (x, y)) in a.iter().zip(b).enumerate() {
        if x != y {
            let (x, y) = (i % WIDTH, i / WIDTH);
            d.pixels += 1;
            d.left = d.left.min(x);
            d.right = d.right.max(x);
            d.top = d.top.min(y);
            d.bottom = d.bottom.max(y);
        }
    }
    Some(d)
}

// Unlike the mGBA comparison even a one-bit channel change is red.
fn side(file: &Path, n: usize, a: &Frame, b: &Frame) -> Result<(), String> {
    let mut diff = Box::new(*b);
    for ((p, l), r) in diff.iter_mut().zip(a).zip(b) {
        *p = if l != r { 31 } else { (*p >> 2) & 0x1ce7 };
    }
    sheet::write(file, &[(n, Box::new(*a)), (n, Box::new(*b)), (n, diff)])
}

/// What differs first in one of the sound's two streams.
fn stream<T: PartialEq + std::fmt::Debug>(name: &str, lift: &[T], rom: &[T]) -> Option<String> {
    let differing = lift.iter().zip(rom).filter(|(a, b)| a != b).count();
    let counts = match (lift.len(), rom.len()) {
        (a, b) if a == b => format!("{a}"),
        (a, b) => format!("the lift's {a} and the ROM's {b}"),
    };
    let first = lift.iter().zip(rom).position(|(a, b)| a != b);
    match first {
        Some(i) => Some(format!(
            "{name} {differing} of {counts} samples, first {i}: lift {:?}, ROM {:?}",
            lift[i], rom[i]
        )),
        None if lift.len() != rom.len() => Some(format!(
            "{name} the same as far as both go, {counts} samples"
        )),
        None => None,
    }
}

fn sound_difference(lift: &Sound, rom: &Sound) -> Option<String> {
    let streams = [
        stream("FIFO", &lift.fifo, &rom.fifo),
        stream("PSG", &lift.psg, &rom.psg),
    ];
    let said: Vec<_> = streams.into_iter().flatten().collect();
    (!said.is_empty()).then(|| said.join("; "))
}

/// The frames that differ, in the picture, the sound or the save chip.
#[derive(Default)]
struct Differs {
    frames: usize,
    stretches: usize,
    first: Option<usize>,
    last: Option<usize>,
}

impl Differs {
    /// Note frame `n`, which differs. Whether a stretch starts with it.
    fn note(&mut self, n: usize) -> bool {
        self.first.get_or_insert(n);
        self.frames += 1;
        let starts = self.last != Some(n - 1);
        self.last = Some(n);
        self.stretches += usize::from(starts);
        starts
    }

    fn line(&self) -> String {
        match self.first {
            None => "the same".into(),
            Some(first) => format!(
                "differs in {} frames in {} stretches, first {first}",
                self.frames, self.stretches
            ),
        }
    }
}

#[derive(Default)]
struct Report {
    frame: usize,
    compared: usize,
    picture: Differs,
    sound: Differs,
    /// What differs in the first such frame.
    sound_first: String,
    chip: Differs,
    /// Compared frames in which the ROM wrote to its save chip: one never
    /// written to matches whatever the lift does.
    wrote: usize,
    /// Compared frames whose FIFOs, and whose PSG, weren't silent on the
    /// ROM: two silent streams match whatever the lift does.
    heard: [usize; 2],
    peak: Option<Peak>,
    stop: Option<Stopped>,
    /// [`Outcome::still`].
    still: Vec<String>,
    /// What the case prints, kept until its turn comes.
    text: String,
}

#[derive(Default)]
struct Stopped {
    frame: usize,
    function: Option<String>,
    /// The whole story.
    why: String,
}

struct Peak {
    n: usize,
    diff: Difference,
    lift: Box<Frame>,
    rom: Box<Frame>,
}

impl Report {
    /// While the lift's pictures were the ROM's.
    fn counted(&self) -> Counted {
        let differs = self
            .picture
            .first
            .map(|n| (n, "its picture differs".into()));
        let stop = self.stop.as_ref().map(|stop| {
            let function = stop.function.as_deref().unwrap_or("no known function");
            (stop.frame, format!("it stopped in {function}"))
        });
        let stop = differs.or(stop);
        Counted {
            frames: stop.as_ref().map_or(self.frame, |(n, _)| n - 1),
            stop,
        }
    }

    fn say(&mut self, line: &str) {
        self.text.push_str(line);
        self.text.push('\n');
    }

    fn stopped(&mut self, frame: usize, (function, text): (Option<String>, String)) {
        self.say(&format!("  STOP frame {frame}: {text}"));
        self.stop = Some(Stopped {
            frame,
            function,
            why: text,
        });
    }

    // The first frame may have only a few pixels of a sprite on screen.
    fn finish_stretch(&mut self, dir: &Path) -> Result<(), String> {
        if let Some(p) = self.peak.take() {
            let d = p.diff;
            let path = dir.join(format!("peak-{}.png", self.picture.stretches));
            side(&path, p.n, &p.lift, &p.rom)?;
            self.say(&format!(
                "  through frame {}, peak at {}: {} pixels x {}-{} y {}-{}  {}",
                self.picture.last.unwrap(),
                p.n,
                d.pixels,
                d.left,
                d.right,
                d.top,
                d.bottom,
                path.display()
            ));
        }
        Ok(())
    }

    fn compare_sound(&mut self, lift: &Sound, rom: &Sound) {
        self.heard[0] += usize::from(rom.fifo.iter().any(|s| *s != (0, 0)));
        self.heard[1] += usize::from(rom.psg.iter().any(|s| *s != (0, 0)));
        if let Some(said) = sound_difference(lift, rom)
            && self.sound.note(self.frame)
            && self.sound.stretches <= 3
        {
            self.say(&format!("  sound frame {}: {said}", self.frame));
            if self.sound.frames == 1 {
                self.sound_first = said;
            }
        }
    }

    fn compare_chip(&mut self, lift: &[u8], rom: &[u8], wrote: bool) {
        self.wrote += usize::from(wrote);
        if lift != rom && self.chip.note(self.frame) && self.chip.stretches <= 3 {
            let said = chip_difference(lift, rom).unwrap_or_default();
            self.say(&format!("  save chip frame {}: {said}", self.frame));
        }
    }

    /// Count a compared picture. Whether a stretch of differing ones starts.
    fn count(&mut self, differs: bool) -> bool {
        self.compared += 1;
        differs && self.picture.note(self.frame)
    }

    /// The first frame whose picture wasn't seen to match: it differs, or
    /// it was never compared, as the lift stopped, the ROM faulted or the
    /// case ended. Frames are compared from 1 on with none left out.
    fn unmatched(&self) -> usize {
        self.picture.first.unwrap_or(self.compared + 1)
    }

    fn compare(&mut self, dir: &Path, lift: &Frame, rom: &Frame) -> Result<(), String> {
        let diff = difference(lift, rom);
        let first = self.count(diff.is_some());
        let Some(d) = diff else {
            return self.finish_stretch(dir);
        };
        if self.picture.stretches <= 3 {
            let n = self.frame;
            if first {
                let file = dir.join(format!("side-{n}.png"));
                side(&file, n, lift, rom)?;
                self.say(&format!(
                    "  frame {n}: {} pixels x {}-{} y {}-{}  {}",
                    d.pixels,
                    d.left,
                    d.right,
                    d.top,
                    d.bottom,
                    file.display()
                ));
            }
            if self.peak.as_ref().is_none_or(|p| d.pixels > p.diff.pixels) {
                self.peak = Some(Peak {
                    n,
                    diff: d,
                    lift: Box::new(*lift),
                    rom: Box::new(*rom),
                });
            }
        }
        Ok(())
    }
}

// SourceMap deliberately skips [missed], where omitted entries are named,
// and which functions are only an asm label.
#[derive(Default, Deserialize)]
struct Extra {
    #[serde(default)]
    missed: HashMap<String, Missed>,
    #[serde(default)]
    functions: HashMap<String, Function>,
}
#[derive(Deserialize)]
struct Function {
    #[serde(default)]
    label: bool,
}
#[derive(Deserialize)]
struct Missed {
    name: String,
}
struct Names {
    map: SourceMap,
    missed: HashMap<u32, String>,
    labels: HashSet<u32>,
}
impl Names {
    fn load(entry: &GameEntry) -> Result<Self, String> {
        // A game may have no names: a case then goes by addresses.
        let extra = match entry.names() {
            Some(names) => toml::from_slice(&book::read(&names)?)
                .map_err(|e| format!("{}: {e}", names.display()))?,
            None => Extra::default(),
        };
        let key = |addr: &str| u32::from_str_radix(addr.trim_start_matches("0x"), 16).ok();
        let missed = extra
            .missed
            .into_iter()
            .filter_map(|(addr, m)| Some((key(&addr)?, m.name)))
            .collect();
        let labels = extra
            .functions
            .iter()
            .filter(|(_, f)| f.label)
            .filter_map(|(addr, _)| key(addr))
            .collect();
        Ok(Self {
            map: crate::map_of(entry)?,
            missed,
            labels,
        })
    }
    fn name(&self, key: u32) -> String {
        self.map
            .functions
            .get(&key)
            .map(|v| v.name.clone())
            .or_else(|| self.missed.get(&key).cloned())
            .unwrap_or_else(|| format!("{key:#010x}"))
    }
    /// The function it stopped in, or the missing one it called, and the
    /// whole story.
    fn stop(&self, log: &Path, err: &str) -> (Option<String>, String) {
        let text = fs::read_to_string(log).unwrap_or_default();
        match text.lines().find_map(Stop::parse) {
            Some(record) => self.explain(record),
            None => (None, format!("{err} {}", text.trim())),
        }
    }
    fn explain(&self, record: Stop) -> (Option<String>, String) {
        let caller = record
            .functions
            .iter()
            .take(3)
            .map(|k| self.name(*k))
            .collect::<Vec<_>>()
            .join(" <- ");
        let mut function = record.functions.first().map(|k| self.name(*k));
        let why = match record.why {
            Why::Panic(msg) => {
                if let Some(key) = msg
                    .split_once("call or jump to 0x")
                    .and_then(|(_, rest)| u32::from_str_radix(rest.split(',').next()?, 16).ok())
                {
                    let missing = self.name(key);
                    let why = format!("{missing} ({msg})");
                    function = Some(missing);
                    why
                } else {
                    msg
                }
            }
            // Where the clock ran out changes from run to run.
            Why::TimeLimit(t) => {
                function = None;
                let at = Some(record.at).filter(|at| !at.is_empty());
                format!(
                    "time limit {t}s{}",
                    at.map_or(String::new(), |at| format!(" {at}"))
                )
            }
        };
        (function, format!("{why} in {caller}"))
    }
}

struct Pair<'a> {
    names: &'a Names,
    dir: PathBuf,
    rom: Runner,
    lift: Option<Runner>,
    report: Report,
    /// What compares the RAM, if it is compared.
    ram: Option<Ram<'a>>,
    /// The ROM's loads and stores that are for nobody.
    lost: Lost,
    /// What plays the ROM's frames, if they are watched.
    eyes: Option<&'a mut dyn Eyes>,
}

/// Plays a frame of the ROM and watches it.
pub trait Eyes {
    /// It counts in the last what the ROM asks for that nobody has, if it is
    /// for a case of a lift.
    fn frame(&mut self, game: &mut game::Game, _: &mut Lost);
    /// How often each function started in that frame on the lift, by its
    /// place among the keys: after [`Eyes::frame`], while a build that
    /// counts shows what the ROM does.
    fn counts(&mut self, _: &[(u32, u32)]) {}
}

/// The functions the ROM runs, for coverage.
struct Covers<'a> {
    named: &'a Named<'a>,
    ran: Ran,
    frame: usize,
}

impl Eyes for Covers<'_> {
    fn frame(&mut self, game: &mut game::Game, lost: &mut Lost) {
        self.frame += 1;
        self.ran.frame(game, lost, self.named, self.frame);
    }
}

impl Pair<'_> {
    /// The ROM's next frame.
    fn rom_frame(&mut self, keys: u16) -> Result<(), String> {
        let Runner::C(g) = &mut self.rom else {
            unreachable!()
        };
        g.platform.keys = keys;
        match &mut self.eyes {
            Some(eyes) => eyes.frame(g, &mut self.lost),
            None => self.lost.frame(g),
        }
        g.fault.as_ref().map_or(Ok(()), |f| Err(f.to_string()))
    }
    fn frame(&mut self, keys: Option<u16>) -> Result<(), String> {
        self.report.frame += 1;
        let n = self.report.frame;
        if let Some(k) = keys {
            // Both are paused at VBlank. The ROM has latched the last keys at
            // the end of run_frame. The native host is about to latch them.
            let Runner::C(g) = &mut self.rom else {
                unreachable!()
            };
            g.bus.io.set_keys(k);
            self.rom_frame(k)?;
            if let Some(lift) = &mut self.lift
                && let Err(e) = lift.play(&[k])
            {
                self.lift = None;
                let stop = self.names.stop(&self.dir.join("native.log"), &e);
                self.report.stopped(n, stop);
            }
        } else {
            self.rom_frame(0)?;
        }
        // Taken even when there is no lift left to compare it with.
        let rom_sound = self.rom.take_sound().ok_or("the ROM's sound isn't kept")?;
        let Runner::C(g) = &mut self.rom else {
            unreachable!()
        };
        let wrote = std::mem::take(&mut g.bus.save.dirty);
        if let Some(lift) = &mut self.lift {
            let sound = lift.take_sound().ok_or("the lift's sound isn't kept")?;
            self.report
                .compare(&self.dir, lift.picture(), self.rom.picture())?;
            self.report.compare_sound(&sound, &rom_sound);
            self.report
                .compare_chip(lift.chip(), self.rom.chip(), wrote);
            if let Some(ram) = &mut self.ram {
                ram.frame(n, keys, [(lift, &sound), (&self.rom, &rom_sound)]);
            }
            if self.report.picture.first.is_none()
                && let (Some(eyes), Some(counts)) = (&mut self.eyes, lift.counts())
            {
                eyes.counts(counts);
            }
        }
        Ok(())
    }
    fn play(&mut self, buttons: &str, until: Option<&str>, max: usize) -> Result<(), String> {
        let map = &self.names.map;
        let cond = until.map(|t| Condition::parse(map, t)).transpose()?;
        if let Some(c) = &cond {
            c.check(map, &self.rom)?;
        }
        let wait = if cond.is_some() { max } else { 0 };
        for key in keys::parse(buttons)?
            .into_iter()
            .chain(std::iter::repeat_n(0, wait))
        {
            self.frame(Some(key))?;
            if cond.as_ref().is_some_and(|c| c.holds(map, &self.rom)) {
                return Ok(());
            }
        }
        if let Some(c) = cond {
            return Err(format!("ROM never reached {}", c.text));
        }
        Ok(())
    }
    fn action(&mut self, a: &Action) -> Result<(), String> {
        let map = &self.names.map;
        let met = |text: &String| Ok(Condition::parse(map, text)?.holds(map, &self.rom));
        let met = a
            .unless
            .iter()
            .map(met)
            .collect::<Result<Vec<_>, String>>()?;
        if !met.is_empty() && met.iter().all(|met| *met) {
            return Ok(());
        }
        edit(&mut self.rom, map, &a.set)?;
        if let Some(lift) = &mut self.lift {
            edit(lift, map, &a.set)?;
        }
        if let Some(ram) = &mut self.ram {
            ram.edit(map, &a.set)?;
        }
        for (at, &value) in &a.chip {
            let at = chip_place(at)?;
            self.rom.write_chip(at, value)?;
            if let Some(lift) = &mut self.lift {
                lift.write_chip(at, value)?;
            }
            if let Some(ram) = &mut self.ram {
                ram.write_chip(at, value)?;
            }
        }
        let moving = |rom: &Runner| match &a.moves {
            Some(name) => Ok(Some(Place::find(map, rom, name)?.number(rom))),
            None => Ok::<_, String>(None),
        };
        let before = moving(&self.rom)?;
        self.play(&a.keys, a.until.as_deref(), a.max.unwrap_or(600))?;
        if before.is_some() && before == moving(&self.rom)? {
            self.report.still.push(a.keys.clone());
        }
        for name in &a.read {
            let p = Place::find(map, &self.rom, name)?;
            self.report.say(&format!(
                "  frame {} ROM {name} = {}",
                self.report.frame,
                p.show(map, &self.rom)
            ));
        }
        for expect in &a.expect {
            let c = Condition::parse(map, expect)?;
            if !c.holds(map, &self.rom) {
                let p = Place::find(map, &self.rom, &c.left)?;
                return Err(format!(
                    "ROM expected {expect}, got {}",
                    p.show(map, &self.rom)
                ));
            }
        }
        Ok(())
    }
    fn run(
        &mut self,
        start: &book::Start,
        suite: &Suite,
        route: &Route,
        look: bool,
    ) -> Result<(), String> {
        self.frame(None)?;
        self.play(
            &start.keys,
            start.until.as_deref(),
            start.max.unwrap_or(1200),
        )?;
        if let Some(keys) = &start.then {
            self.play(keys, None, 0)?;
        }
        let ready = format!("  {} ready frame {}", start.name, self.report.frame);
        self.report.say(&ready);
        let mut actions = Vec::new();
        for prefix in &route.before {
            actions.extend(
                suite
                    .prefix
                    .get(prefix)
                    .ok_or_else(|| format!("no prefix {prefix}"))?,
            );
        }
        actions.extend(&route.step);
        let mut pictures = Vec::new();
        for (i, a) in actions.iter().enumerate() {
            let result = self.action(a);
            if look || result.is_err() {
                pictures.push((self.report.frame, Box::new(*self.rom.picture())));
                if result.is_err() || i + 1 == actions.len() {
                    sheet::write(&self.dir.join("route.png"), &pictures)?;
                }
            }
            result.map_err(|e| format!("step {} frame {}: {e}", i + 1, self.report.frame))?;
        }
        Ok(())
    }
}

// Leave unrelated files alone, including pictures copied out for triage.
fn prepare(dir: &Path) -> std::io::Result<()> {
    fs::create_dir_all(dir)?;
    for f in fs::read_dir(dir)? {
        let f = f?;
        let name = f.file_name();
        let name = name.to_string_lossy();
        if name == "route.png"
            || ["side-", "peak-"].iter().any(|prefix| {
                name.strip_prefix(prefix)
                    .and_then(|s| s.strip_suffix(".png"))
                    .is_some_and(|s| s.parse::<usize>().is_ok())
            })
        {
            fs::remove_file(f.path())?;
        }
    }
    Ok(())
}

/// MB one case may take: for each host its cap, and room for its interpreter.
const fn case_mb(hosts: u64) -> u64 {
    hosts * (runner::COMPARE_MB + 128)
}
/// MB left to the rest of the machine.
const KEPT_MB: u64 = 3 * 1024;

/// How many cases of so many hosts to run at once: one a core, if all of them fit in the
/// memory available even with every host at its cap. An error if not even
/// one does.
fn default_jobs(available_mb: u64, cores: usize, hosts: u64) -> Result<usize, Failed> {
    let fit = available_mb.saturating_sub(KEPT_MB) / case_mb(hosts);
    if fit == 0 {
        return Err(Failed::could_not_run(format!(
            "only {available_mb} MB available, need {} MB to run a case; try again later",
            KEPT_MB + case_mb(hosts)
        )));
    }
    Ok(usize::try_from(fit).unwrap_or(cores).min(cores))
}

/// Do `work` on every item, `jobs` at a time, and `show` each result in the
/// items' order as soon as those before it are shown. After an error no
/// new item starts, and the first error in the items' order is returned.
fn in_order<T: Sync, R: Send>(
    jobs: usize,
    items: &[T],
    work: impl Fn(&T) -> Result<R, String> + Sync,
    mut show: impl FnMut(R),
) -> Result<(), String> {
    let next = AtomicUsize::new(0);
    let (send, results) = mpsc::channel();
    thread::scope(|scope| {
        for _ in 0..jobs.min(items.len()) {
            let (send, next, work) = (send.clone(), &next, &work);
            let worker = move || {
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some(item) = items.get(i) else { break };
                    let result = work(item);
                    if result.is_err() {
                        next.store(items.len(), Ordering::Relaxed);
                    }
                    if send.send((i, result)).is_err() {
                        break;
                    }
                }
            };
            // As much stack as the main thread has.
            thread::Builder::new()
                .stack_size(8 << 20)
                .spawn_scoped(scope, worker)
                .map_err(|e| e.to_string())?;
        }
        drop(send);
        let mut waiting = BTreeMap::new();
        let mut turn = 0;
        for (i, result) in results {
            waiting.insert(i, result);
            while let Some(result) = waiting.remove(&turn) {
                show(result?);
                turn += 1;
            }
        }
        Ok(())
    })
}

/// What every case shares.
struct Bench<'a> {
    entry: &'a GameEntry,
    suite: &'a Suite,
    names: Names,
    bins: build::Bins,
    stacks: Stacks,
    cartridge: Cartridge,
    look: bool,
    /// Where each case gets a folder for its pictures.
    out: PathBuf,
}

/// The ROM's side of every case.
struct Cartridge {
    rom: &'static [u8],
    spins: &'static [u32],
}

impl Cartridge {
    fn read(entry: &GameEntry) -> Result<Self, String> {
        let rom = Box::leak(book::read(&entry.rom())?.into_boxed_slice());
        let mut spins = Vec::new();
        runtime::spins::listed(&runtime::sha1::sha1(rom), |e| spins.push(e));
        spins.sort_unstable();
        Ok(Self {
            rom,
            spins: Box::leak(spins.into_boxed_slice()),
        })
    }

    /// What the save chip holds at a start.
    fn save(&self, start: &book::Start) -> Result<Vec<u8>, String> {
        let file = start
            .save
            .as_ref()
            .map(|save| book::read(&book::data(save)));
        cartridge_save(file.transpose()?, Kind::detect(self.rom))
    }

    fn boot(&self, save: &[u8]) -> Box<game::Game> {
        let pad = game::Pad {
            sound: Some(Sound::default()),
            ..game::Pad::default()
        };
        let mut g = Box::new(game::Game::new(self.rom, pad));
        g.set_timing(runtime::Timing::Native);
        g.spin_list = self.spins;
        game::insert_save(&mut g, save);
        g
    }
}

/// What a case came to, whatever its file expects.
pub(super) enum End {
    Same,
    /// From `frame` on, in the picture, or else the sound, or else the save
    /// chip, or else only RAM.
    Differs {
        what: &'static str,
        frame: usize,
    },
    /// Whether or not something differed before.
    Stopped {
        frame: usize,
        function: String,
        why: String,
    },
    /// The ROM didn't get where it should, and why.
    Skipped(String),
}

impl End {
    fn of(route: &Result<(), String>, report: &Report, ram: Option<&(usize, String)>) -> Self {
        let differs = |what, of: &Differs| of.first.map(|frame| Self::Differs { what, frame });
        if let Err(why) = route {
            return Self::Skipped(why.clone());
        }
        if let Some(stop) = &report.stop {
            // Of the new lifter's functions only the message tells which.
            let inner = stop
                .why
                .split_once("(in ")
                .and_then(|s| s.1.split_once(')'));
            let inner = inner.map(|(name, _)| name);
            let function = inner.or(stop.function.as_deref());
            return Self::Stopped {
                frame: stop.frame,
                function: function.unwrap_or("no known function").into(),
                why: stop.why.clone(),
            };
        }
        differs("picture", &report.picture)
            .or_else(|| differs("sound", &report.sound))
            .or_else(|| differs("save chip", &report.chip))
            .or_else(|| ram.map(|&(frame, _)| Self::Differs { what: "RAM", frame }))
            .unwrap_or(Self::Same)
    }
}

/// How one case went.
pub(super) struct Outcome {
    /// What it prints.
    pub(super) text: String,
    verdict: Verdict,
    pub(super) end: End,
    /// The keys of each step that should have moved something and didn't.
    pub(super) still: Vec<String>,
    /// The functions it ran, if asked for.
    ran: Option<Ran>,
    /// The first frame where a part of it didn't match ([`Report::unmatched`]).
    unmatched: usize,
    /// How many it played on the ROM.
    pub(super) frames: usize,
    pub(super) ram: ram::Seen,
    /// How often the lift, and the ROM, read or wrote where there is no memory.
    nowhere: [u64; 2],
}

/// What all the cases or routes of a run showed beside their pictures.
#[derive(Default)]
struct Shown {
    ram: ram::All,
    nowhere: [u64; 2],
    /// Those where the two did it a different number of times.
    apart: Vec<String>,
}

impl Shown {
    fn add(&mut self, name: &str, outcome: &Outcome) {
        self.ram.add(name, outcome.frames, &outcome.ram);
        let [lift, rom] = outcome.nowhere;
        self.nowhere = [self.nowhere[0] + lift, self.nowhere[1] + rom];
        if lift != rom {
            self.apart.push(format!("{name} {lift} and {rom}"));
        }
    }

    /// `filled` is whether there was a build to compare RAM with.
    fn report(&self, filled: bool, known: &ram::Known, map: &SourceMap) -> String {
        let mut out = match filled {
            true => self.ram.report(known, map),
            false => format!("{NO_RAM}\n"),
        };
        let [lift, rom] = self.nowhere;
        if lift + rom > 0 {
            out += &format!(
                "reads and writes where there is no memory: the lift {lift}, the ROM {rom}"
            );
            if !self.apart.is_empty() {
                out += &format!("; not the same number in {}", self.apart.join(", "));
            }
            out.push('\n');
        }
        out
    }
}

/// What a run says that has no build with junk in its locals.
const NO_RAM: &str = "RAM NOT compared: there is no --filled build";

impl Bench<'_> {
    /// Run one case, noting which functions it runs if given their names.
    fn case(&self, route: &Route, named: Option<&Named>) -> Result<Outcome, String> {
        let id = &route.name;
        let mut report = Report::default();
        report.say(id);
        let dir = self.out.join(id);
        prepare(&dir).map_err(|e| e.to_string())?;
        let start = self.entry.start(&route.start)?;
        let save = self.cartridge.save(&start)?;
        let g = self.cartridge.boot(&save);
        let log = fs::File::create(dir.join("native.log")).map_err(|e| e.to_string())?;
        let lift = match Runner::lift(&self.bins.lift, &save, Some(log)) {
            Ok(lift) => Some(lift),
            Err(e) => {
                report.stopped(1, self.names.stop(&dir.join("native.log"), &e));
                None
            }
        };
        // Of a lift that doesn't start, its stop says it all.
        let mut ram = None;
        let mut unstarted = None;
        if let (Some(filled), Some(_)) = (&self.bins.filled, &lift) {
            let (rom, log) = (self.cartridge.boot(&save), dir.join("filled.log"));
            match Ram::start(filled, &self.stacks, rom, &save, &log) {
                Ok(started) => ram = Some(started),
                Err(why) => unstarted = Some((1, why)),
            }
        }
        let mut covers = named.map(|named| Covers {
            named,
            ran: Ran::default(),
            frame: 0,
        });
        let mut pair = Pair {
            lost: Lost::new(g.bus.cart()),
            names: &self.names,
            dir,
            rom: Runner::C(g),
            lift,
            report,
            ram,
            eyes: covers.as_mut().map(|covers| covers as &mut dyn Eyes),
        };
        let result = pair.run(&start, self.suite, route, self.look);
        pair.report.finish_stretch(&pair.dir)?;
        let Runner::C(g) = &pair.rom else {
            unreachable!()
        };
        // It says at its end what it did where there is no memory.
        drop(pair.lift.take());
        let log = fs::read_to_string(pair.dir.join("native.log")).unwrap_or_default();
        let nowhere = Nowhere::find(&log);
        let astray = say_nowhere(&mut pair.report, &nowhere, &pair.lost);
        let ram = pair.ram.take().map(|ram| ram.end(g.low_sp));
        let ram = ram.unwrap_or(ram::Seen {
            wrong: unstarted,
            ..ram::Seen::default()
        });
        let wrong = &ram.wrong;
        let r = &mut pair.report;
        if let Some(skip) = &ram.skip {
            r.say(&format!("  RAM not compared: {skip}"));
        }
        let end = match End::of(&result, r, wrong.as_ref()) {
            End::Same if astray.is_some() => End::Differs {
                what: "where it reads and writes",
                frame: r.frame,
            },
            end => end,
        };
        let wrong_at = wrong.as_ref().map_or(usize::MAX, |w| w.0);
        let unmatched = r.unmatched().min(wrong_at);
        let verdict = match result {
            Err(e) => Verdict::Unexpected(format!("route error: {e}")),
            Ok(()) => judge(route.known.as_ref(), r.picture.first, r.stop.as_ref())
                .with_sound(judge_sound(
                    route.known_sound.as_ref(),
                    &r.sound,
                    &r.sound_first,
                ))
                .with_chip(judge_chip(r.chip.first))
                .with_ram(judge_ram(route.known_ram.as_ref(), wrong.as_ref())),
        };
        let verdict = match (verdict, astray) {
            (Verdict::Unexpected(why), _) => Verdict::Unexpected(why),
            (_, Some(why)) => Verdict::Unexpected(why),
            (verdict, None) => verdict,
        };
        let word = match &verdict {
            Verdict::Unexpected(why) => {
                r.say(&format!("  {why}"));
                "FAIL"
            }
            Verdict::Known | Verdict::KnownSound => {
                if let Some(known) = &route.known {
                    r.say(&format!("  {}", known.cause));
                }
                if let Some(known) = &route.known_sound {
                    r.say(&format!("  sound: {}", known.cause));
                }
                if let Some(known) = &route.known_ram {
                    r.say(&format!("  RAM: {}", known.cause));
                }
                "KNOWN"
            }
            Verdict::Pass => "PASS",
        };
        let line = format!(
            "{word} {id}: {} frames compared of {}, picture {}, sound {} (FIFO heard in {}, PSG in {}), save chip {} (written in {}), RAM {}, stop {}",
            r.compared,
            r.frame,
            r.picture.line(),
            r.sound.line(),
            r.heard[0],
            r.heard[1],
            r.chip.line(),
            r.wrote,
            ram.line(r.frame),
            r.stop.as_ref().map_or("-".into(), |s| s.frame.to_string())
        );
        r.say(&line);
        Ok(Outcome {
            text: std::mem::take(&mut r.text),
            verdict,
            end,
            still: std::mem::take(&mut r.still),
            unmatched,
            frames: r.frame,
            ram,
            nowhere: [nowhere.times(), pair.lost.times()],
            ran: covers.map(|covers| covers.ran),
        })
    }
}

/// Says how often the lift read or wrote what nobody has, and the ROM, by the
/// end; why that is a fault, if the lift did it where the ROM doesn't.
fn say_nowhere(r: &mut Report, lift: &Nowhere, rom: &Lost) -> Option<String> {
    let (times, roms) = (lift.times(), rom.times());
    if times + roms == 0 {
        return None;
    }
    r.say(&format!(
        "  reads and writes where there is no memory: the lift {times}, the ROM {roms}"
    ));
    let wrong = rom.against(lift);
    let more = match wrong.len() {
        0 => return None,
        n if n > 3 => format!("; and {} more places", n - 3),
        _ => String::new(),
    };
    let first = wrong[..wrong.len().min(3)].join("; ");
    Some(format!(
        "it reads or writes where there is no memory and the ROM doesn't: {first}{more}"
    ))
}

/// What both sides' save chip, a `kind`, holds at the start: the file's
/// bytes, or a new cartridge's.
fn cartridge_save(file: Option<Vec<u8>>, kind: Kind) -> Result<Vec<u8>, String> {
    let size = kind.file_size();
    match file {
        // The host reads just as many.
        Some(save) if save.len() != size => Err(format!(
            "expected a save of {size} bytes, got {}",
            save.len()
        )),
        Some(save) => Ok(save),
        None => Ok(vec![0xff; size]),
    }
}

/// How far a lift that counted got in a case.
pub struct Counted {
    pub frames: usize,
    /// Why it counted no more, and in which frame.
    pub stop: Option<(usize, String)>,
}

/// Play the cases named (all of them if none is) on the ROM, each with a
/// watcher that `make` gives its place among them, and beside it on `lift`,
/// a build that counts, if there is one. `end` takes what it saw, on the same
/// thread, and `show` gets that in the cases' order.
pub fn watch<W: Eyes, R: Send>(
    entry: &GameEntry,
    only: &[String],
    jobs: Option<usize>,
    lift: Option<&Path>,
    make: impl Fn(usize) -> W + Sync,
    end: impl Fn(W) -> R + Sync,
    mut show: impl FnMut(&str, R, Option<Counted>),
) -> Result<(), String> {
    let folder = Path::new(CASES).join(&entry.name);
    let suite = Suite::load(&folder, entry)?;
    if let Some(id) = only
        .iter()
        .find(|id| !suite.case.iter().any(|c| c.name == **id))
    {
        return Err(format!("unknown case {id}"));
    }
    let chosen = |c: &&Route| only.is_empty() || only.contains(&c.name);
    let cases: Vec<(usize, &Route)> = suite.case.iter().filter(chosen).enumerate().collect();
    let names = Names::load(entry)?;
    let cartridge = Cartridge::read(entry)?;
    let jobs = jobs_for(jobs, 1)?;
    in_order(
        jobs,
        &cases,
        |(i, route)| {
            let start = entry.start(&route.start)?;
            // Apart from compare-lift's own pictures.
            let dir = Path::new(OUT).join("evidence").join(&entry.name);
            let dir = dir.join(&route.name);
            prepare(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
            let save = cartridge.save(&start)?;
            let mut eyes = make(*i);
            let mut report = Report::default();
            let host = lift.and_then(|bin| {
                let log = fs::File::create(dir.join("native.log")).map_err(|e| e.to_string());
                match log.and_then(|log| Runner::counting(bin, &save, log)) {
                    Ok(host) => Some(host),
                    Err(e) => {
                        report.stopped(1, names.stop(&dir.join("native.log"), &e));
                        None
                    }
                }
            });
            let rom = cartridge.boot(&save);
            let mut pair = Pair {
                lost: Lost::new(rom.bus.cart()),
                names: &names,
                dir,
                rom: Runner::C(rom),
                lift: host,
                report,
                ram: None,
                eyes: Some(&mut eyes),
            };
            let played = pair.run(&start, &suite, route, false);
            played.map_err(|e| format!("{}: {e}", route.name))?;
            let counted = lift.map(|_| pair.report.counted());
            Ok((route.name.as_str(), end(eyes), counted))
        },
        |(name, seen, counted)| show(name, seen, counted),
    )
}

/// The programs to compare: `bin` and `filled`, or what the crate at `base`
/// (default the game's lift in out/) builds.
fn programs(
    bin: Option<PathBuf>,
    filled: Option<PathBuf>,
    base: Option<&Path>,
    entry: &GameEntry,
) -> Result<build::Bins, Failed> {
    if bin.is_none() && filled.is_some() {
        return Err("--filled goes with --bin".into());
    }
    Ok(match (bin, base) {
        (Some(_), Some(_)) => return Err("choose either --base or --bin".into()),
        (Some(lift), None) => {
            // Before the cases, each of which would only say it again.
            let save = cartridge_save(None, Kind::detect(&book::read(&entry.rom())?))?;
            for path in [Some(&lift), filled.as_ref()].into_iter().flatten() {
                Runner::check(path, &save)?;
            }
            build::Bins { lift, filled }
        }
        (None, Some(base)) => build::stock(base, entry)?,
        (None, None) => {
            let lift = Path::new("out").join(format!("lift-{}", entry.name));
            build::stock(&lift, entry)?
        }
    })
}

/// How many cases to run at once, if the caller doesn't say.
fn jobs_for(asked: Option<usize>, hosts: u64) -> Result<usize, Failed> {
    match asked {
        Some(n) => Ok(n),
        None => default_jobs(
            build::available_mb()?,
            thread::available_parallelism().map_or(1, usize::from),
            hosts,
        ),
    }
}

/// How [`play_all`] is to go.
#[derive(Default)]
pub(super) struct How {
    pub(super) bin: Option<PathBuf>,
    pub(super) filled: Option<PathBuf>,
    pub(super) base: Option<PathBuf>,
    pub(super) jobs: Option<usize>,
    pub(super) look: bool,
}

/// Play routes that no file holds as cases are played, and `show` how each
/// ended, in their order. Each has a folder in `out/compare-lift/GAME-NAME`.
/// What they showed beside their pictures, for the end.
pub(super) fn play_all(
    entry: &GameEntry,
    name: &str,
    routes: &[Route],
    how: How,
    mut show: impl FnMut(&str, Outcome),
) -> Result<String, Failed> {
    let known = ram::Known::load(&entry.name)?;
    let mut shown = Shown::default();
    let bench = Bench {
        entry,
        suite: &Suite {
            prefix: Shared::load(&Path::new(CASES).join(&entry.name))?.prefix,
            case: Vec::new(),
        },
        names: Names::load(entry)?,
        bins: programs(how.bin, how.filled, how.base.as_deref(), entry)?,
        stacks: Stacks::of(&entry.name)?,
        cartridge: Cartridge::read(entry)?,
        look: how.look,
        out: Path::new(OUT).join(format!("{}-{name}", entry.name)),
    };
    // After the build, whose memory is free again.
    let jobs = jobs_for(how.jobs, bench.bins.hosts())?;
    in_order(
        jobs,
        routes,
        |route| Ok((route.name.clone(), bench.case(route, None)?)),
        |(name, outcome)| {
            shown.add(&name, &outcome);
            show(&name, outcome);
        },
    )?;
    Ok(shown.report(bench.bins.filled.is_some(), &known, &bench.names.map))
}

/// The score's line, and whether every case did what its file says.
pub fn run(args: &[String]) -> Result<(String, bool), Failed> {
    let mut args = args.iter();
    let mut game = "emerald";
    let mut bin = None;
    let mut filled = None;
    let mut base = None;
    let mut look = false;
    let mut quiet = false;
    let mut coverage = None;
    let mut jobs = None;
    let mut only = Vec::new();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--game" => game = args.next().ok_or("--game needs a game")?,
            "--look" => look = true,
            "--score" => quiet = true,
            "--coverage" => coverage = Some(Coverage::default()),
            "--jobs" => {
                let n = args.next().and_then(|n| n.parse().ok());
                jobs = Some(
                    n.filter(|n| *n > 0)
                        .ok_or("--jobs needs a number above 0")?,
                );
            }
            "--bin" => bin = Some(PathBuf::from(args.next().ok_or("--bin needs a program")?)),
            "--filled" => {
                filled = Some(PathBuf::from(
                    args.next().ok_or("--filled needs a program")?,
                ));
            }
            "--base" => base = Some(Path::new(args.next().ok_or("--base needs a crate")?)),
            _ if arg.starts_with('-') => return Err(format!("unknown option {arg}").into()),
            _ => only.push(arg),
        }
    }
    let entry = GameEntry::named(game)?;
    let folder = Path::new(CASES).join(game);
    let suite = Suite::load(&folder, &entry)?;
    for id in &only {
        if !suite.case.iter().any(|c| c.name == **id) {
            return Err(format!("unknown case {id}").into());
        }
    }
    // Before a build of minutes. The saves aren't in the repo.
    let chosen = |c: &&Route| only.is_empty() || only.contains(&&c.name);
    for route in suite.case.iter().filter(chosen) {
        if let Some(save) = &entry.start(&route.start)?.save
            && !book::data(save).is_file()
        {
            return Err(Failed::could_not_run(format!(
                "{} needs the save {save}, which isn't in $GBAA_DATA",
                route.name
            )));
        }
    }
    let names = Names::load(&entry)?;
    let bins = programs(bin, filled, base, &entry)?;
    let known = ram::Known::load(game)?;
    let cartridge = Cartridge::read(&entry)?;
    let cases: Vec<&Route> = suite.case.iter().filter(chosen).collect();
    if cases.is_empty() {
        return Err(format!("no cases in {}", folder.display()).into());
    }
    // After the build, whose memory is free again.
    let jobs = jobs_for(jobs, bins.hosts())?;
    if !quiet {
        eprintln!("{} cases, {} at a time", cases.len(), jobs.min(cases.len()));
    }
    let bench = Bench {
        entry: &entry,
        suite: &suite,
        names,
        bins,
        stacks: Stacks::of(game)?,
        cartridge,
        look,
        out: Path::new(OUT).join(game),
    };
    let named = coverage
        .is_some()
        .then(|| Named::new(&bench.names.map, &bench.names.labels));
    let mut score = Score::default();
    let mut unexpected = Vec::new();
    let mut shown = Shown::default();
    in_order(
        jobs,
        &cases,
        |route| Ok((route.name.clone(), bench.case(route, named.as_ref())?)),
        |(name, outcome)| {
            score.add(&outcome.verdict);
            shown.add(&name, &outcome);
            if let (Some(all), Some(ran)) = (&mut coverage, &outcome.ran) {
                all.add(ran, outcome.unmatched);
            }
            if let Verdict::Unexpected(why) = &outcome.verdict {
                unexpected.push(format!("FAIL {name}: {why}"));
            }
            if !quiet {
                print!("{}", outcome.text);
            }
        },
    )?;
    if let (Some(all), Some(named)) = (&coverage, &named) {
        println!("{}", all.report(named, bench.names.missed.len()));
    }
    let filled = bench.bins.filled.is_some();
    if !quiet {
        print!("{}", shown.report(filled, &known, &bench.names.map));
    }
    // Again at the end: the factory shows a session a check's last lines.
    if !quiet {
        for line in &unexpected {
            println!("{line}");
        }
    }
    let ram = if filled { "" } else { ", RAM not compared" };
    Ok((score.line() + ram, score.unexpected == 0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_bit_differences_at_the_edges_count() {
        let a = [0; WIDTH * HEIGHT];
        let mut b = a;
        assert_eq!(difference(&a, &b), None);
        b[WIDTH - 1] = 1;
        b[WIDTH * (HEIGHT - 1) + 2] = 1 << 10;
        assert_eq!(
            difference(&a, &b),
            Some(Difference {
                pixels: 2,
                left: 2,
                right: WIDTH - 1,
                top: 0,
                bottom: HEIGHT - 1
            })
        );
    }

    #[test]
    fn one_matching_frame_separates_stretches() {
        let mut differs = Differs::default();
        assert_eq!([2, 3, 5].map(|n| differs.note(n)), [true, false, true]);
        assert_eq!(differs.first, Some(2));
        assert_eq!(differs.frames, 3);
        assert_eq!(differs.stretches, 2);
    }

    #[test]
    fn every_sample_of_both_streams_counts() {
        let rom = Sound {
            fifo: vec![(1, 2), (3, 4)],
            psg: vec![(5, 6), (7, 8)],
        };
        assert_eq!(sound_difference(&rom, &rom), None);
        let mut lift = rom.clone();
        lift.fifo[1].1 = 5;
        assert_eq!(
            sound_difference(&lift, &rom).unwrap(),
            "FIFO 1 of 2 samples, first 1: lift (3, 5), ROM (3, 4)"
        );
        lift = rom.clone();
        lift.psg[0].0 = 0;
        lift.psg.pop();
        assert_eq!(
            sound_difference(&lift, &rom).unwrap(),
            "PSG 1 of the lift's 1 and the ROM's 2 samples, first 0: lift (0, 6), ROM (5, 6)"
        );
        // One sample more is a difference too.
        lift = rom.clone();
        lift.fifo.push((0, 0));
        assert!(sound_difference(&lift, &rom).unwrap().contains("3 and"));
    }

    #[test]
    fn wrong_ram_fails_a_case_unless_it_is_marked_where_it_starts() {
        let known = KnownPart {
            differs: 700,
            cause: "A lost store.".into(),
        };
        let wrong = (700, String::from("a byte"));
        let unexpected = |v| matches!(v, Verdict::Unexpected(_));
        assert_eq!(judge_ram(None, None), Verdict::Pass);
        assert_eq!(judge_ram(Some(&known), Some(&wrong)), Verdict::Known);
        assert!(unexpected(judge_ram(None, Some(&wrong))));
        assert!(unexpected(judge_ram(Some(&known), None)));
        assert!(unexpected(judge_ram(
            Some(&known),
            Some(&(701, String::new()))
        )));
        let why = || judge_ram(None, Some(&wrong));
        assert!(unexpected(Verdict::Pass.with_ram(why())));
        assert!(unexpected(Verdict::Known.with_ram(why())));
        assert_eq!(
            Verdict::KnownSound.with_ram(Verdict::Pass),
            Verdict::KnownSound
        );
        assert_eq!(Verdict::Pass.with_ram(Verdict::Known), Verdict::Known);
    }

    #[test]
    fn the_sound_is_judged_apart_from_the_picture() {
        let known = KnownSound {
            differs: 700,
            how: "PSG 1".into(),
            frames: 2,
            cause: "A cry.".into(),
        };
        let known = Some(&known);
        let sound = |known, now: Option<(usize, usize, &str)>| {
            let (first, frames, how) = now.map_or((None, 0, ""), |n| (Some(n.0), n.1, n.2));
            let differs = Differs {
                first,
                frames,
                ..Differs::default()
            };
            judge_sound(known, &differs, how)
        };
        assert_eq!(sound(None, None), Verdict::Pass);
        assert_eq!(sound(known, Some((700, 2, "PSG 1"))), Verdict::Known);
        for (known, now) in [
            (None, Some((700, 2, "PSG 1"))),
            (known, None),
            (known, Some((701, 2, "PSG 1"))),
            // Another difference in the same frame, and more of them later.
            (known, Some((700, 2, "FIFO 1"))),
            (known, Some((700, 3, "PSG 1"))),
        ] {
            let sound = || sound(known, now);
            assert!(matches!(sound(), Verdict::Unexpected(why) if why.starts_with("sound ")));
            // Neither a good picture nor a known bad one hides it.
            for picture in [Verdict::Pass, Verdict::Known] {
                assert_eq!(picture.with_sound(sound()), sound());
            }
        }
        let both = |picture: Verdict, sound| picture.with_sound(sound);
        assert_eq!(both(Verdict::Pass, Verdict::Pass), Verdict::Pass);
        assert_eq!(both(Verdict::Pass, Verdict::Known), Verdict::KnownSound);
        assert_eq!(both(Verdict::Known, Verdict::Pass), Verdict::Known);
        assert_eq!(both(Verdict::Known, Verdict::Known), Verdict::Known);
        let wrong = || Verdict::Unexpected("a stop".into());
        assert_eq!(both(wrong(), Verdict::Known), wrong());
    }

    #[test]
    fn only_compared_frames_that_match_are_matched() {
        let mut report = Report::default();
        assert_eq!(report.unmatched(), 1);
        for frame in 1..=3 {
            report.frame = frame;
            report.compared += 1;
        }
        // The ROM faults in frame 4, before the pictures are compared.
        report.frame = 4;
        assert_eq!(report.unmatched(), 4);
        report.compared += 1;
        report.picture.note(4);
        report.frame = 5;
        report.compared += 1;
        assert_eq!(report.unmatched(), 4);
    }

    /// A route alone may have too few of these to fail, and all of them many.
    #[test]
    fn what_every_route_showed_is_added_up() {
        let outcome = |lift, rom| Outcome {
            text: String::new(),
            verdict: Verdict::Pass,
            end: End::Same,
            still: vec![],
            ran: None,
            unmatched: 101,
            frames: 100,
            ram: ram::Seen {
                compared: 90,
                ..ram::Seen::default()
            },
            nowhere: [lift, rom],
        };
        let mut shown = Shown::default();
        for (name, lift, rom) in [("a", 2, 2), ("b", 6, 2), ("c", 0, 0)] {
            shown.add(name, &outcome(lift, rom));
        }
        let (known, map) = (ram::Known::default(), SourceMap::default());
        let said = shown.report(true, &known, &map);
        assert!(
            said.contains("NOT compared in 30 frames of 3: a 10, b 10, c 10"),
            "{said}"
        );
        let nowhere = "reads and writes where there is no memory: the lift 8, the ROM 4; not the \
                       same number in b 6 and 2\n";
        assert!(said.ends_with(nowhere), "{said}");
        let without = shown.report(false, &known, &map);
        assert_eq!(without, format!("{NO_RAM}\n{nowhere}"));
    }

    #[test]
    fn a_place_that_the_rom_never_goes_to_is_a_fault() {
        use native_record::nowhere::Place;
        let rom = Lost::new(runtime::bus::Cart {
            len: 0,
            eeprom: false,
        });
        let mut r = Report::default();
        assert_eq!(say_nowhere(&mut r, &Nowhere::default(), &rom), None);
        assert_eq!(r.text, "");
        let place = |i| {
            let function = "Show".into();
            let (times, first) = (1, i << 8);
            (
                (i, i),
                Place {
                    times,
                    first,
                    function,
                },
            )
        };
        let why = say_nowhere(&mut r, &Nowhere((0..5).map(place).collect()), &rom).unwrap();
        assert!(r.text.contains("the lift 5, the ROM 0"));
        assert!(
            why.contains("1 times near 0x00000200, first in Show, the ROM 0; and 2 more places")
        );
    }

    const MARK: &str = r#"
start = "rustboro"
[known]
stop = { frame = 900, function = "Missing" }
cause = "Nothing lifted it."
[[step]]
keys = "a"
"#;

    fn stopped(frame: usize, function: &str) -> Option<Stopped> {
        Some(Stopped {
            frame,
            function: Some(function.into()),
            ..Stopped::default()
        })
    }

    #[test]
    fn a_known_failure_holds_until_it_changes() {
        let route: Route = toml::from_str(MARK).unwrap();
        let known = route.known.as_ref();
        let judged = |first, stop: Option<Stopped>| match judge(known, first, stop.as_ref()) {
            Verdict::Pass => "pass".into(),
            Verdict::Known | Verdict::KnownSound => "known".into(),
            Verdict::Unexpected(why) => why,
        };
        let unchanged = judged(None, stopped(900, "Missing"));
        assert_eq!(unchanged, "known");
        let fixed = judged(None, None);
        assert!(fixed.contains("passes now"), "{fixed}");
        // Changed: another function, a stop or a picture sooner, a stop
        // later, the picture alone, and a stop that names no function.
        let nameless = Some(Stopped {
            frame: 900,
            ..Stopped::default()
        });
        for (first, stop, how) in [
            (None, stopped(900, "Other"), "differently"),
            (None, stopped(800, "Missing"), "earlier"),
            (Some(850), stopped(900, "Missing"), "earlier"),
            (None, stopped(950, "Missing"), "later"),
            (Some(900), None, "differently"),
            (None, nameless, "differently"),
            // A wrong picture in the marked frame, and the stop after it.
            (Some(900), stopped(904, "Missing"), "differently"),
            (Some(900), stopped(900, "Missing"), "differently"),
        ] {
            let why = judged(first, stop);
            assert!(why.starts_with(&format!("fails {how}: ")), "{why}");
        }
    }

    #[test]
    fn a_known_picture_holds_until_the_lift_stops() {
        let known = Known {
            differs: Some(700),
            stop: None,
            cause: "A blend.".into(),
        };
        let at = |first, stop: Option<Stopped>| judge(Some(&known), first, stop.as_ref());
        assert_eq!(at(Some(700), None), Verdict::Known);
        assert_ne!(at(Some(700), stopped(900, "Missing")), Verdict::Known);
        assert_ne!(at(Some(701), None), Verdict::Known);
    }

    #[test]
    fn a_picture_and_a_stop_are_marked_apart() {
        let known = Known {
            differs: Some(700),
            stop: Some(KnownStop {
                frame: 900,
                function: "Missing".into(),
            }),
            cause: "A blend, then a call to nothing.".into(),
        };
        let at = |first, stop: Option<Stopped>| judge(Some(&known), first, stop.as_ref());
        assert_eq!(at(Some(700), stopped(900, "Missing")), Verdict::Known);
        assert_ne!(at(Some(700), stopped(800, "Missing")), Verdict::Known);
        assert_ne!(at(Some(700), None), Verdict::Known);
        assert_ne!(at(None, stopped(900, "Missing")), Verdict::Known);
        assert_ne!(at(None, stopped(700, "Missing")), Verdict::Known);
    }

    #[test]
    fn an_unmarked_failure_is_unexpected() {
        assert_eq!(judge(None, None, None), Verdict::Pass);
        assert!(matches!(judge(None, Some(3), None), Verdict::Unexpected(_)));
    }

    #[test]
    fn the_score_names_the_unexpected_only_when_there_are_some() {
        let mut score = Score::default();
        for v in [Verdict::Pass, Verdict::Pass, Verdict::Known] {
            score.add(&v);
        }
        assert_eq!(
            score.line(),
            "compare-lift: 2 passing, 1 known failures, 3 total"
        );
        score.add(&Verdict::KnownSound);
        score.add(&Verdict::Unexpected(String::new()));
        assert_eq!(
            score.line(),
            "compare-lift: 2 passing, 2 known failures (1 of sound alone), 1 unexpected, 5 total"
        );
    }

    #[test]
    fn the_default_count_fits_the_memory_and_the_cores() {
        assert_eq!(default_jobs(64 * 1024, 24, 1), Ok(24));
        assert_eq!(default_jobs(KEPT_MB + 5 * case_mb(1) + 1, 24, 1), Ok(5));
        assert_eq!(default_jobs(KEPT_MB + case_mb(1), 24, 1), Ok(1));
        // Too little for one runs none.
        for short in [32, KEPT_MB, KEPT_MB + case_mb(1) - 1] {
            let why = default_jobs(short, 24, 1).unwrap_err();
            assert!(why.could_not_run);
            let why = why.why;
            assert!(why.starts_with(&format!("only {short} MB")), "{why}");
        }
    }

    #[test]
    fn results_show_in_order_whatever_finishes_first() {
        // The first item ends only once the last has.
        let (send, wait) = mpsc::channel();
        let wait = std::sync::Mutex::new(wait);
        let mut shown = Vec::new();
        let work = |i: &usize| {
            match i {
                0 => wait.lock().unwrap().recv().unwrap(),
                4 => send.send(()).unwrap(),
                _ => {}
            }
            Ok(*i)
        };
        in_order(2, &[0, 1, 2, 3, 4], work, |i| shown.push(i)).unwrap();
        assert_eq!(shown, [0, 1, 2, 3, 4]);
    }

    #[test]
    fn one_job_runs_one_at_a_time_and_an_error_ends_it() {
        let running = AtomicUsize::new(0);
        let started = AtomicUsize::new(0);
        let mut shown = Vec::new();
        let work = |i: &usize| {
            assert_eq!(running.fetch_add(1, Ordering::SeqCst), 0);
            started.fetch_add(1, Ordering::SeqCst);
            thread::yield_now();
            running.fetch_sub(1, Ordering::SeqCst);
            if *i == 2 { Err("two".into()) } else { Ok(*i) }
        };
        let end = in_order(1, &[0, 1, 2, 3, 4], work, |i| shown.push(i));
        assert_eq!(end, Err("two".to_string()));
        assert_eq!(shown, [0, 1]);
        assert_eq!(started.load(Ordering::SeqCst), 3);
    }

    #[test]
    fn every_case_file_reads() {
        // Relative to the package, where cargo runs tests: lanes share built
        // binaries, and a path compiled in names the lane that built this.
        let games: Vec<_> = fs::read_dir("cases")
            .unwrap()
            .map(|dir| dir.unwrap().path())
            .collect();
        assert!(games.iter().any(|dir| dir.ends_with("emerald")));
        for dir in games {
            let game = dir.file_name().unwrap().to_str().unwrap();
            let suite = Suite::load(&dir, &GameEntry::named(game).unwrap()).unwrap();
            assert!(!suite.case.is_empty(), "{game}");
            let steps = suite.case.iter().flat_map(|c| &c.step);
            for step in steps.chain(suite.prefix.values().flatten()) {
                keys::parse(&step.keys).unwrap();
                for at in step.chip.keys() {
                    chip_place(at).unwrap();
                }
            }
        }
    }

    #[test]
    fn a_differing_save_chip_is_never_a_known_failure() {
        let rom = vec![0xff; 0x8000];
        assert_eq!(chip_difference(&rom, &rom), None);
        let mut lift = rom.clone();
        lift[0x1010] = 3;
        lift[0x1011] = 4;
        lift[0x4000] = 5;
        assert_eq!(
            chip_difference(&lift, &rom).unwrap(),
            "3 bytes in sectors [1, 4], first 0x01010: lift 0x03, ROM 0xff"
        );
        let mut report = Report {
            frame: 7,
            ..Report::default()
        };
        report.compare_chip(&rom, &rom, true);
        assert_eq!((report.chip.first, report.wrote), (None, 1));
        report.compare_chip(&lift, &rom, false);
        assert_eq!((report.chip.first, report.wrote), (Some(7), 1));
        let wrong = || judge_chip(Some(7));
        for other in [Verdict::Pass, Verdict::Known, Verdict::KnownSound] {
            assert_eq!(other.with_chip(wrong()), wrong());
        }
        assert_eq!(Verdict::Known.with_chip(judge_chip(None)), Verdict::Known);
    }

    #[test]
    fn a_place_on_the_save_chip_is_hex() {
        assert_eq!(chip_place("0x01010"), Ok(0x1010));
        assert!(chip_place("7184").is_err());
        assert!(chip_place("0x").is_err());
    }

    #[test]
    fn a_start_with_no_save_has_an_erased_chip() {
        let sram = |file| cartridge_save(file, Kind::Sram);
        assert_eq!(sram(None), Ok(vec![0xff; 0x8000]));
        assert_eq!(sram(Some(vec![3; 0x8000])), Ok(vec![3; 0x8000]));
        // The host would take what is left over for its first keys.
        assert!(sram(Some(vec![3; 0x2_0000])).is_err());
    }
}
