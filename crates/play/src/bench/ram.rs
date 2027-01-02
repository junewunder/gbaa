//! All of RAM in a playthrough case, after every frame: the lift's against
//! the ROM's in the interpreter, from the same presses. A store that is lost
//! shows here where no picture ever does.
//!
//! C copies what it never set: a struct's padding, a name past its end mark.
//! That is whatever was on the stack before, so some bytes differ with
//! nothing wrong. Two more runs tell those from a fault: the ROM, with
//! [`JUNK`] in the stack that each `sub sp` opens ([`Opens`]), and the lift
//! built with the same in every frame of its functions (`guest`'s `fill`).
//! Where a byte of the lift isn't the ROM's or changes with the junk:
//!
//! - One that the ROM has with junk and without is set. The lift has to have
//!   the ROM's, with junk and without: else it lost a store, also where it
//!   has the right byte by chance.
//! - One that is junk in the ROM nobody set there. In the lift it is the
//!   same byte of junk, and nobody set it there either; or no junk reaches
//!   it. Then the lift set it where the ROM doesn't, by too wide a store or
//!   too long a copy, and it is told as not proven.
//! - One that junk changed to something else was worked out from a local
//!   nobody set, and fails.
//!
//! Both take their interrupts where a lift does (`Timing::Native`), or a
//! frame could end in the middle of a loop on one side only. Left out are the
//! stacks ([`Stacks`]), the video memory (the pictures are compared) and the
//! saves. Where a game that switches tasks stores a return address, a lift
//! has another word ([`Returns`]). And what a function stores of a register it
//! never set is its caller's in the ROM, where no junk shows it: a lift has
//! junk there, and only what is named may ([`Known`]).
use super::{
    Value, edit,
    runner::{self, Runner},
};
use crate::game::{Game, Pad, Sound};
use armv4t::decode::{AluOp, Instr, Reg, decode_arm, decode_thumb};
use codegen::names::SourceMap;
use guest::JUNK;
use runtime::debug::{Access, Debugger, Watch};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::{self, Display, Formatter, Write as _},
    fs,
    ops::Range,
    path::Path,
};

/// Bytes that are known to be copied from where nobody set them.
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Left {
    start: u32,
    end: u32,
    /// The local, and the store that copies it here.
    from: String,
}

/// Words that hold where a task goes on: an address inside a function of the
/// cartridge. A lift's functions don't know theirs, and what is written by
/// hand for the switcher stores a word of its own. Only that word, and only
/// there, is no fault.
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Returns {
    start: u32,
    end: u32,
    /// What the lift has there.
    lift: u32,
    /// For who reads the file.
    #[serde(rename = "why")]
    _why: String,
}

impl Returns {
    /// Whether the word at `a` is one, by the four's RAM from there on.
    fn hold(all: &[Returns], a: u32, word: [u32; 4]) -> bool {
        let [lift, filled, rom, with] = word;
        let code = matches!(rom >> 24, 8 | 9) && rom & 1 != 0;
        let has = |r: &Returns| (r.start..r.end).contains(&a) && r.lift == lift;
        all.iter().any(has) && lift == filled && rom == with && code
    }
}

#[derive(Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Known {
    #[serde(default)]
    leftover: Vec<Left>,
    /// The same of a register: what a function's caller had in it.
    #[serde(default)]
    register: Vec<Left>,
    #[serde(default)]
    returns: Vec<Returns>,
}

impl Known {
    /// Who is known to leave such bytes in `game`: game-derived, so private.
    pub fn load(game: &str) -> Result<Self, String> {
        let left = Path::new("mods").join(game).join("leftovers.toml");
        if !left.is_file() {
            return Ok(Self::default());
        }
        let text = crate::book::read(&left)?;
        toml::from_slice(&text).map_err(|e| format!("{}: {e}", left.display()))
    }
    fn from(&self, a: u32) -> Option<&str> {
        let of = |l: &&Left| (l.start..l.end).contains(&a);
        self.leftover.iter().find(of).map(|l| &*l.from)
    }
    /// Whether the byte at `a` is a register's that nobody set: it is one that
    /// is named, and the lift has nothing but junk there.
    fn unset(&self, a: u32, [lift, filled, rom, with]: Held) -> bool {
        let named = self.register.iter().any(|l| (l.start..l.end).contains(&a));
        named && lift == JUNK[a as usize % 4] && lift == filled && rom == with
    }
}

/// Where the stacks end: above are the words the BIOS and its handler share.
const STACKS_END: u32 = 0x0300_7ff0;

/// What is below is no IWRAM.
const STACKS_START: u32 = 0x0300_0000;
const IWRAM: usize = 0x8000;

/// Where a game has stacks, and return addresses elsewhere.
#[derive(Clone)]
pub struct Stacks {
    /// Those outside IWRAM, as the holes file has them (`[[stack]]`): a task
    /// switcher's, one a task.
    tasks: Vec<Range<u32>>,
    known: Known,
}

impl Stacks {
    /// Those of the game of that name.
    pub fn of(game: &str) -> Result<Self, String> {
        let known = Known::load(game)?;
        let at = format!("mods/{game}/holes.toml");
        if !Path::new(&at).is_file() {
            let tasks = vec![];
            return Ok(Self { tasks, known });
        }
        let text = fs::read_to_string(&at).map_err(|e| format!("{at}: {e}"))?;
        let all = Self::parse(&text).map_err(|e| format!("{at}: {e}"))?;
        Ok(Self { known, ..all })
    }
    fn parse(holes: &str) -> Result<Self, String> {
        /// The file's other tables are another's.
        #[derive(Deserialize)]
        struct Holes {
            #[serde(default)]
            stack: Vec<Stack>,
        }
        #[derive(Deserialize)]
        struct Stack {
            start: u32,
            end: u32,
        }
        let all: Holes = toml::from_str(holes).map_err(|e| e.to_string())?;
        let tasks = all.stack.iter().map(|s| s.start..s.end).collect();
        Ok(Self {
            tasks,
            known: Known::default(),
        })
    }
    /// Whether `to..from` is in one: what an instruction opens of it.
    fn hold(&self, to: u32, from: u32) -> bool {
        to >= STACKS_START && from <= STACKS_END
            || self.tasks.iter().any(|s| to >= s.start && from <= s.end)
    }
    /// What a case leaves out, where the lowest in IWRAM was at `low_sp`.
    fn skip(&self, low_sp: u32, opened: &BTreeSet<u32>) -> Skip {
        let task = |a: &&u32| self.tasks.iter().any(|s| s.contains(*a));
        Skip {
            low_sp,
            words: opened.iter().filter(task).count(),
        }
    }
    /// Whether `a` is in one, where the lowest in IWRAM was at `low_sp`. What
    /// a task never `opened` of its own is memory like any other.
    fn have(&self, a: u32, low_sp: u32, opened: &BTreeSet<u32>) -> bool {
        let task = |s: &Range<u32>| s.contains(&a) && opened.contains(&(a & !3));
        (low_sp..STACKS_END).contains(&a) || self.tasks.iter().any(task)
    }
}

/// The stacks of a case, in which nothing is compared: from the ROM's lowest sp
/// in IWRAM up, and so many words that tasks opened of theirs.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Skip {
    low_sp: u32,
    words: usize,
}

impl Display for Skip {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        let low = self.low_sp.min(STACKS_END);
        let bytes = STACKS_END - low;
        write!(f, "{low:#010x}..{STACKS_END:#010x} ({bytes} bytes), ")?;
        write!(
            f,
            "from the ROM's lowest sp, and {} words of tasks' stacks",
            self.words
        )
    }
}

/// A byte: the lift's, the filled one's, the ROM's, the filled ROM's.
type Held = [u8; 4];

/// A frame, and a byte in it.
type At = (usize, Held);

/// What a byte is that isn't the ROM's or changes with junk, what matters
/// most last.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Is {
    /// The switcher's own word for where a task goes on ([`Returns`]).
    Goes,
    /// A register's that nobody set ([`Known::unset`]).
    Register,
    /// On the lift's stack, lower than the ROM's ever was, where the ROM
    /// sets nothing either.
    Deeper,
    /// The same where the ROM only cleared it, with most of IWRAM. The lift has
    /// the ROM's: only junk shows that its stack was there.
    Cleared,
    /// From a local that nobody set, here and in the ROM.
    Left,
    /// From one in the ROM, and not the ROM's: nothing shows what it is here.
    Unproven,
    Wrong,
}

impl Is {
    /// Whether it is no fault only because a lift can't do as the ROM does.
    fn let_pass(self) -> bool {
        matches!(self, Is::Goes | Is::Register | Is::Deeper | Is::Cleared)
    }
    /// Junk goes by where it was in the local, not where it is now.
    fn of([lift, filled, rom, with]: Held) -> Is {
        match () {
            _ if rom == with || !JUNK.contains(&with) => Is::Wrong,
            _ if filled == with => Is::Left,
            _ if filled != lift => Is::Wrong,
            _ => Is::Unproven,
        }
    }
}

/// How a byte differs.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Byte {
    /// It was never another than the ROM's: only the filled build shows it.
    chance: bool,
    /// The worst that it was, and the first time it was wrong.
    is: Is,
    wrong: Option<At>,
}

/// The bytes that differ, by address.
pub type Bytes = BTreeMap<u32, Byte>;

/// Adds what differs in frame `n`, of the RAM of each in [`Held`]'s order.
fn compare(bytes: &mut Bytes, n: usize, all: [&[u8]; 4], known: &Known) {
    const PAGE: usize = 256;
    for p in (0..all[0].len()).step_by(PAGE) {
        let [lift, filled, rom, _] = all.map(|ram| &ram[p..ram.len().min(p + PAGE)]);
        if lift == rom && filled == rom {
            continue;
        }
        for i in p..p + rom.len() {
            let held = all.map(|ram| ram[i]);
            if held[0] == held[2] && held[1] == held[2] {
                continue;
            }
            let word = i & !3;
            let words = || {
                all.map(|ram| {
                    let word = ram.get(word..word + 4).and_then(|w| w.try_into().ok());
                    u32::from_le_bytes(word.unwrap_or_default())
                })
            };
            let returns = &known.returns;
            let goes =
                !returns.is_empty() && Returns::hold(returns, runner::address(word), words());
            let is = match () {
                _ if goes => Is::Goes,
                _ if known.unset(runner::address(i), held) => Is::Register,
                _ => Is::of(held),
            };
            let b = bytes.entry(runner::address(i)).or_insert(Byte {
                chance: true,
                is,
                wrong: None,
            });
            b.chance &= held[0] == held[2];
            b.is = b.is.max(is);
            if is == Is::Wrong {
                b.wrong.get_or_insert((n, held));
            }
        }
    }
}

/// Puts [`JUNK`] in what an instruction opens of the stack: one that only
/// lowers sp, not one that stores there as it does.
pub struct Opens<'a> {
    stacks: &'a Stacks,
    /// The words that tasks have opened so far.
    opened: &'a mut BTreeSet<u32>,
    unset: &'a mut Unset,
    /// pc, sp and the cpsr, before the instruction that runs.
    was: [u32; 3],
}

impl Watch for Opens<'_> {
    fn access(&mut self, a: Access) {
        if a.write {
            self.unset.store(a.addr, a.width);
        }
    }
}

impl Debugger<Pad> for Opens<'_> {
    fn before(&mut self, g: &mut Game) {
        let (pc, cpsr) = (g.cpu.pc, g.cpu.cpsr);
        self.was = [pc, g.cpu.r[13], cpsr];
        let call = match cpsr & armv4t::interp::T_BIT != 0 {
            true => Some(u32::from(g.bus.read16(pc & !1)))
                .filter(|i| i >> 8 == 0xdf)
                .map(|i| i & 0xff),
            false => Some(g.bus.read32(pc & !3))
                .filter(|i| i >> 24 & 0xf == 0xf)
                .filter(|&i| g.cpu.cond_passes(decode_arm(i, pc & !3).cond()))
                .map(|i| i >> 16 & 0xff),
        };
        if let Some(call) = call {
            let [what, to, r2] = [0, 1, 2].map(|i| g.cpu.r[i]);
            let (n, fill) = (r2 & 0x1f_ffff, r2 & 1 << 24 != 0);
            match call {
                // RegisterRamReset, if IWRAM is asked for, and HardReset.
                1 if what & 2 == 0 => {}
                1 | 0x26 => self.unset.copy(STACKS_START, 0x7e00, true),
                // CpuSet, of words or halfwords, and CpuFastSet, of eight words.
                0xb if r2 & 1 << 26 != 0 => self.unset.copy(to, n * 4, fill),
                0xb => self.unset.copy(to & !1, n * 2, fill),
                0xc => self.unset.copy(to, n.next_multiple_of(8) * 4, fill),
                _ => {}
            }
        }
    }
    fn watching(&self) -> bool {
        true
    }
    fn after(&mut self, g: &mut Game) {
        let ([pc, from, cpsr], to) = (self.was, g.cpu.r[13]);
        let mode = |cpsr: u32| cpsr & 0x1f;
        if to >= from || !self.stacks.hold(to, from) || mode(cpsr) != mode(g.cpu.cpsr) {
            return;
        }
        let instr = match cpsr & armv4t::interp::T_BIT != 0 {
            true => decode_thumb(g.bus.read16(pc & !1), pc & !1),
            false => decode_arm(g.bus.read32(pc & !3), pc & !3),
        };
        let (lowers, stores) = match instr {
            Instr::Alu { rd, op, .. } => {
                let sum = matches!(op, AluOp::Sub | AluOp::Add);
                (rd == Reg::Sp && sum, false)
            }
            Instr::Block { rn, load, .. } => (false, rn == Reg::Sp && !load),
            Instr::Store { .. } => (false, true),
            _ => return,
        };
        // Another task's stack isn't opened by going on there.
        if (lowers || stores) && to < STACKS_START {
            self.opened.extend((to & !3..from).step_by(4));
        }
        if lowers {
            for a in to..from {
                g.bus.write8(a, JUNK[a as usize % 4]);
            }
        }
    }
}

/// The lift and the ROM with junk in their locals, beside them in one case.
pub struct Ram<'a> {
    filled: Runner,
    /// The ROM, with junk in what it opens of its stack.
    with: Runner,
    stacks: &'a Stacks,
    /// The words that tasks have opened so far.
    opened: BTreeSet<u32>,
    bytes: Bytes,
    unset: Unset,
    /// The frames compared: the case's first ones, with none left out.
    compared: usize,
    /// Nothing more is looked at once a picture, a save chip or a stop shows
    /// that one went another way, and how, if it was one of these two. Another
    /// sound is no end: what it is made of is in RAM, where it shows.
    over: bool,
    wrong: Option<(usize, String)>,
}

impl<'a> Ram<'a> {
    pub fn start(
        filled: &Path,
        stacks: &'a Stacks,
        rom: Box<Game>,
        save: &[u8],
        log: &Path,
    ) -> Result<Self, String> {
        let log = fs::File::create(log).map_err(|e| format!("{}: {e}", log.display()))?;
        let filled = Runner::lift(filled, save, Some(log));
        Ok(Self {
            filled: filled.map_err(|e| format!("the lift with junk in its locals: {e}"))?,
            with: Runner::C(rom),
            stacks,
            opened: BTreeSet::new(),
            bytes: Bytes::new(),
            unset: Unset::default(),
            compared: 0,
            over: false,
            wrong: None,
        })
    }

    pub fn edit(&mut self, map: &SourceMap, set: &BTreeMap<String, Value>) -> Result<(), String> {
        // They stand still, where a pointer may lead nowhere yet.
        if self.over {
            return Ok(());
        }
        edit(&mut self.filled, map, set)?;
        edit(&mut self.with, map, set)
    }

    pub fn write_chip(&mut self, at: usize, value: u8) -> Result<(), String> {
        if self.over {
            return Ok(());
        }
        self.filled.write_chip(at, value)?;
        self.with.write_chip(at, value)
    }

    /// Frame `n`, which the lift and the ROM have played with the same `keys`.
    pub fn frame(&mut self, n: usize, keys: Option<u16>, [lift, rom]: [(&Runner, &Sound); 2]) {
        // What the lift does wrong there is the case's own failure.
        self.over |= lift.0.picture() != rom.0.picture() || lift.0.chip() != rom.0.chip();
        if self.over {
            return;
        }
        match self.beside(n, keys, [lift, rom]) {
            Ok(()) => self.compared += 1,
            Err(why) => {
                self.over = true;
                self.wrong = Some((n, format!("{why} in frame {n}")));
            }
        }
    }

    fn beside(
        &mut self,
        n: usize,
        keys: Option<u16>,
        [lift, rom]: [(&Runner, &Sound); 2],
    ) -> Result<(), String> {
        let (Runner::C(with), Runner::C(was)) = (&mut self.with, rom.0) else {
            unreachable!()
        };
        if let Some(k) = keys {
            with.bus.io.set_keys(k);
        }
        with.platform.keys = keys.unwrap_or(0);
        with.run_frame_debug(&mut Opens {
            stacks: self.stacks,
            opened: &mut self.opened,
            unset: &mut self.unset,
            was: [0; 3],
        });
        let sound = with.platform.sound.as_mut().map(std::mem::take);
        let same = with.platform.picture[..] == was.platform.picture[..];
        if with.fault.is_some() || !same || sound.as_ref() != Some(rom.1) {
            return Err("the ROM goes another way with junk in its locals".into());
        }
        let name = "the lift with junk in its locals";
        if let Some(k) = keys {
            let played = self.filled.play(&[k]);
            played.map_err(|e| format!("{name} stops ({e})"))?;
        }
        if self.filled.picture() != rom.0.picture() {
            return Err(format!("{name} draws another picture"));
        }
        // The lift's own, which may be known to be another than the ROM's.
        if self.filled.take_sound().as_ref() != Some(lift.1) {
            return Err(format!("{name} makes another sound"));
        }
        if self.filled.chip() != rom.0.chip() {
            return Err(format!("{name} has another save"));
        }
        let ram = |g: &Game| [&g.bus.ewram[..], &g.bus.iwram[..]].concat();
        self.unset.frame(&was.bus.iwram[..]);
        let (was, with) = (ram(was), ram(with));
        compare(
            &mut self.bytes,
            n,
            [lift.0.ram(), self.filled.ram(), &was, &with],
            &self.stacks.known,
        );
        Ok(())
    }

    /// What was seen of it all, where the ROM's lowest sp in IWRAM was at
    /// `low_sp`.
    pub fn end(mut self, low_sp: u32) -> Seen {
        self.bytes
            .retain(|&a, _| !self.stacks.have(a, low_sp, &self.opened));
        deeper(&mut self.bytes, self.filled.low_sp()..low_sp, &self.unset);
        let wrong = first_wrong(&self.bytes).into_iter().chain(self.wrong);
        Seen {
            wrong: wrong.min_by_key(|w| w.0),
            bytes: self.bytes,
            compared: self.compared,
            skip: Some(self.stacks.skip(low_sp, &self.opened)),
        }
    }
}

/// What a case showed of its RAM.
#[derive(Default)]
pub struct Seen {
    /// The bytes that differ outside the stacks.
    pub bytes: Bytes,
    /// What is wrong first, if anything, and in which frame.
    pub wrong: Option<(usize, String)>,
    /// The frames compared: its first ones, with none left out.
    pub compared: usize,
    /// None if it never started.
    pub skip: Option<Skip>,
}

impl Seen {
    /// In words, of a case of so many frames.
    pub fn line(&self, frames: usize) -> String {
        let rest = match frames - self.compared.min(frames) {
            0 => String::new(),
            n => format!(", not compared in the last {n} frames"),
        };
        match &self.wrong {
            Some((n, _)) => format!("wrong first {n}{rest}"),
            None if self.compared == 0 => "not compared".into(),
            None if rest.is_empty() => "the same".into(),
            None => format!("the same to frame {}{rest}", self.compared),
        }
    }
}

/// Where in IWRAM the ROM stored nothing: by no instruction, no `CpuSet` and no
/// `CpuFastSet`, and no frame's end has shown another byte than the first. What
/// stays unseen is what DMA puts there, and the BIOS's other functions (those
/// that unpack, and the sound's), where a frame ends with the value of before.
struct Unset {
    first: Vec<u8>,
    set: Vec<bool>,
    /// What one fill of most of IWRAM cleared, as a game's start does.
    cleared: Vec<bool>,
}

impl Default for Unset {
    fn default() -> Self {
        Self {
            first: vec![],
            set: vec![false; IWRAM],
            cleared: vec![false; IWRAM],
        }
    }
}

impl Unset {
    fn store(&mut self, a: u32, bytes: u32) {
        mark(&mut self.set, a, bytes);
    }
    /// What the BIOS copies to `a`, or fills there with one value.
    fn copy(&mut self, a: u32, bytes: u32, fill: bool) {
        let clears = fill && bytes as usize >= IWRAM / 2;
        let of = if clears {
            &mut self.cleared
        } else {
            &mut self.set
        };
        mark(of, a, bytes);
    }
    fn frame(&mut self, iwram: &[u8]) {
        if self.first.is_empty() {
            self.first = iwram.to_vec();
        }
        for ((set, was), now) in self.set.iter_mut().zip(&self.first).zip(iwram) {
            *set |= was != now;
        }
    }
    /// What lets the byte at `a` pass, which the lift always had as the ROM if
    /// `chance`.
    fn pass(&self, a: u32, chance: bool) -> Option<Is> {
        let at = a.wrapping_sub(STACKS_START) as usize;
        match (self.set.get(at)?, self.cleared[at]) {
            (true, _) => None,
            (false, false) => Some(Is::Deeper),
            (false, true) => chance.then_some(Is::Cleared),
        }
    }
}

fn mark(of: &mut [bool], a: u32, bytes: u32) {
    if a >> 24 == STACKS_START >> 24 {
        for i in 0..(bytes as usize).min(IWRAM) {
            of[(a as usize + i) % IWRAM] = true;
        }
    }
}

/// How much lower than the ROM's a lift's stack may go: more than a frame or
/// two is a fault of its own.
const DEEPER: u32 = 0x100;

/// A lift opens all of a function's frame as it starts, which the ROM's may
/// do after a call, so its stack can go lower. What differs there, in
/// `below`, is no fault where the ROM never set anything.
fn deeper(bytes: &mut Bytes, below: Range<u32>, unset: &Unset) {
    let start = below.start.max(below.end.saturating_sub(DEEPER));
    for (&a, b) in bytes.range_mut(start.min(below.end)..below.end) {
        if let Some(is) = unset.pass(a, b.chance) {
            (b.is, b.wrong) = (is, None);
        }
    }
}

/// The byte that is wrong first.
fn first_wrong(bytes: &Bytes) -> Option<(usize, String)> {
    let wrong = bytes.iter().filter_map(|(a, b)| Some((a, b.wrong?)));
    let (a, (n, [l, f, r, w])) = wrong.min_by_key(|w| w.1.0)?;
    let why = format!(
        "{a:#010x} in frame {n} is {l:#04x} in the lift and {f:#04x} there with junk in \
         locals, {r:#04x} in the ROM and {w:#04x} there with junk"
    );
    Some((n, why))
}

/// A byte of some cases: how many have it, the worst it is in any, and
/// whether in all it was the ROM's by chance.
type Of = (usize, Is, bool);

/// What all the cases showed.
#[derive(Default)]
pub struct All {
    bytes: BTreeMap<u32, Of>,
    /// The cases in which every frame was compared, and the frames compared in
    /// all of them.
    whole: usize,
    frames: usize,
    /// Those with frames that weren't, and how many.
    part: Vec<(String, usize)>,
    /// The most that one left out of its stacks in IWRAM, and which, and the
    /// most of tasks' stacks.
    low_sp: Option<(u32, String)>,
    words: usize,
}

impl All {
    /// Adds what the case `name`, of so many frames, showed.
    pub fn add(&mut self, name: &str, frames: usize, seen: &Seen) {
        add(&mut self.bytes, &seen.bytes);
        self.frames += seen.compared;
        match frames - seen.compared.min(frames) {
            0 => self.whole += 1,
            n => self.part.push((name.into(), n)),
        }
        if let Some(skip) = seen.skip {
            self.words = self.words.max(skip.words);
            if self.low_sp.as_ref().is_none_or(|l| skip.low_sp < l.0) {
                self.low_sp = Some((skip.low_sp, name.into()));
            }
        }
    }

    pub fn report(&self, known: &Known, map: &SourceMap) -> String {
        let mut out = format!(
            "RAM compared in {} frames, in every one of {} cases",
            self.frames, self.whole
        );
        if !self.part.is_empty() {
            let left: usize = self.part.iter().map(|p| p.1).sum();
            let each = self.part.iter().map(|(name, n)| format!("{name} {n}"));
            let each = each.collect::<Vec<_>>().join(", ");
            let _ = write!(
                out,
                "; NOT compared in {left} frames of {}: {each}",
                self.part.len()
            );
        }
        out.push('\n');
        if let Some((low_sp, name)) = &self.low_sp {
            let (low_sp, words) = (*low_sp, self.words);
            let skip = Skip { low_sp, words };
            let _ = writeln!(out, "RAM left out at most: {skip} (lowest in {name})");
        }
        out + &report(&self.bytes, known, map)
    }
}

/// All the cases' bytes, a line for each run of them from one place.
fn report(cases: &BTreeMap<u32, Of>, known: &Known, map: &SourceMap) -> String {
    let count = |of: &dyn Fn(u32, &Of) -> bool| cases.iter().filter(|c| of(*c.0, c.1)).count();
    let of = |is: Is| count(&|_, c| c.1 == is);
    let chance = count(&|_, c| c.2 && !c.1.let_pass());
    let passed = count(&|_, c| c.1.let_pass());
    let named = count(&|a, c| c.1 == Is::Left && known.from(a).is_some());
    let mut out = format!(
        "RAM: {} bytes aren't the ROM's and {chance} could be others: {} a local's that nobody \
         set, the ROM neither ({named} by a known store), {} not proven, {} wrong\n\
         RAM let pass: {} bytes of where tasks go on, {} of registers nobody set, {} on the \
         lift's stack below the ROM's, {} there that the ROM cleared as it started\n",
        cases.len() - chance - passed,
        of(Is::Left),
        of(Is::Unproven),
        of(Is::Wrong),
        of(Is::Goes),
        of(Is::Register),
        of(Is::Deeper),
        of(Is::Cleared),
    );
    let mut all = cases.iter().peekable();
    while let Some((&a, c)) = all.next() {
        let (mut end, from) = (a + 1, known.from(a));
        while all
            .next_if(|(b, d)| **b == end && *d == c && known.from(end) == from)
            .is_some()
        {
            end += 1;
        }
        let at = match map.data.range(..=a).next_back() {
            Some((s, d)) if d.size.is_some_and(|n| u64::from(a - s) < n) => {
                format!("{}+{:#x}", d.name, a - s)
            }
            _ => "no variable".into(),
        };
        let from = match (c.1, from) {
            (Is::Wrong, _) => "WRONG",
            (Is::Goes, _) => "let pass: where a task goes on",
            (Is::Register, _) => "let pass: of a register that nobody set",
            (Is::Deeper, _) => "let pass: the lift's stack, below the ROM's",
            (Is::Cleared, _) => {
                "let pass: the lift's stack, below the ROM's, which cleared this as it started: \
                 only junk shows it"
            }
            (Is::Unproven, _) => {
                "the ROM leaves it unset, and junk didn't reach it in the lift: not proven"
            }
            (Is::Left, Some(from)) => from,
            (Is::Left, None) => "store not known",
        };
        let now = if c.2 { ", the ROM's by chance" } else { "" };
        let _ = writeln!(
            out,
            "  {a:#010x} {} bytes, {at}, in {} cases{now}: {from}",
            end - a,
            c.0
        );
    }
    out
}

/// Adds one case's to all.
fn add(all: &mut BTreeMap<u32, Of>, case: &Bytes) {
    for (&a, b) in case {
        let of = all.entry(a).or_insert((0, Is::Goes, true));
        *of = (of.0 + 1, of.1.max(b.is), of.2 & b.chance);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const J: u8 = JUNK[2];
    const AT: usize = 302;

    /// What a byte is that each has so, and whether it is the ROM's by chance.
    fn found(held: Held) -> Option<(Is, bool)> {
        let all = held.map(|b| {
            let mut ram = vec![7; 600];
            ram[AT] = b;
            ram
        });
        let mut bytes = Bytes::new();
        compare(
            &mut bytes,
            1,
            [0, 1, 2, 3].map(|i| &all[i][..]),
            &Known::default(),
        );
        assert!(bytes.keys().all(|&k| k == 0x0200_0000 + AT as u32));
        let b = bytes.values().next()?;
        assert_eq!(b.wrong.is_some(), b.is == Is::Wrong);
        Some((b.is, b.chance))
    }

    #[test]
    fn a_task_goes_on_where_a_lift_cant_say() {
        let known = Known {
            returns: vec![Returns {
                start: 0x0200_0000,
                end: 0x0200_0004,
                lift: 0x0100_0001,
                _why: String::new(),
            }],
            ..Known::default()
        };
        let goes = 0x0800_9413u32.to_le_bytes();
        let differ = |lift: [u8; 4], rom: [u8; 4], at: usize| {
            let put = |w: [u8; 4]| {
                let mut ram = [0; 8];
                ram[at..at + 4].copy_from_slice(&w);
                ram
            };
            let (lift, rom) = (put(lift), put(rom));
            let mut bytes = Bytes::new();
            compare(&mut bytes, 1, [&lift, &lift, &rom, &rom], &known);
            bytes.values().filter(|b| b.is != Is::Goes).count()
        };
        let own = [1, 0, 0, 1];
        assert_eq!(differ(own, goes, 0), 0);
        // Another place, other words of the lift's, and no address.
        assert_eq!(differ(own, goes, 4), 3);
        assert_eq!(differ([0; 4], goes, 0), 3);
        assert_eq!(differ([0x15, 0x94, 0, 8], goes, 0), 1);
        assert_eq!(differ(own, [1, 2, 3, 4], 0), 3);
    }

    #[test]
    fn a_register_nobody_set_is_let_pass_only_where_it_is_named() {
        let known = Known {
            register: vec![Left {
                start: 0x0200_0002,
                end: 0x0200_0004,
                from: String::new(),
            }],
            ..Known::default()
        };
        let is = |lift: [u8; 4], filled: [u8; 4], rom: [u8; 4], with: [u8; 4]| {
            let mut bytes = Bytes::new();
            compare(&mut bytes, 1, [&lift, &filled, &rom, &with], &known);
            bytes.values().map(|b| b.is).collect::<Vec<_>>()
        };
        let (rom, junk) = ([1, 2, 0, 3], [1, 2, JUNK[2], JUNK[3]]);
        assert_eq!(is(junk, junk, rom, rom), [Is::Register; 2]);
        // Beside it, a value that isn't junk, and one that the ROM sets.
        assert_eq!(is(JUNK, JUNK, rom, rom)[..2], [Is::Wrong; 2]);
        assert_eq!(is([1, 2, 4, 3], [1, 2, 4, 3], rom, rom), [Is::Wrong]);
        assert_eq!(is(junk, rom, rom, rom), [Is::Wrong; 2]);
    }

    /// A byte that is wrong at so far into IWRAM.
    fn wrong(at: u32) -> (u32, Byte) {
        let b = Byte {
            chance: true,
            is: Is::Wrong,
            wrong: Some((1, [0, J, 0, 0])),
        };
        (STACKS_START + at, b)
    }

    fn passed(bytes: &Bytes) -> Vec<u32> {
        let passed = bytes.iter().filter(|b| b.1.is == Is::Deeper);
        passed.map(|b| b.0 - STACKS_START).collect()
    }

    #[test]
    fn a_lifts_stack_may_go_lower_where_the_rom_sets_nothing() {
        let mut unset = Unset::default();
        unset.frame(&[0; 32]);
        let mut ram = [0; 32];
        ram[17] = 5;
        unset.frame(&ram);
        unset.frame(&[0; 32]);
        // The byte it had: no frame's end shows that.
        unset.store(STACKS_START + 18, 2);
        // And what is no IWRAM.
        unset.store(0x0200_0014, 4);
        let at = |i: u32| STACKS_START + i;
        let mut bytes: Bytes = [15, 16, 17, 18, 19, 20, 23, 24].map(wrong).into();
        deeper(&mut bytes, at(16)..at(24), &unset);
        // Not below it, not what the ROM set for a while or ever stored, not
        // the ROM's own.
        assert_eq!(passed(&bytes), [16, 20, 23]);
        assert_eq!(first_wrong(&bytes).unwrap().0, 1);
        // A build that doesn't say how low it went lets nothing pass.
        let mut bytes: Bytes = [wrong(16)].into();
        deeper(&mut bytes, u32::MAX..at(24), &unset);
        assert!(passed(&bytes).is_empty());
    }

    /// A game's start clears its variables too: where one may be, the lift has
    /// to have left what the ROM has. A smaller fill sets a variable.
    #[test]
    fn what_the_rom_only_cleared_is_let_pass_if_only_junk_shows_it() {
        let mut unset = Unset::default();
        unset.copy(STACKS_START, 0x7000, true);
        unset.copy(STACKS_START + 0x20, 4, true);
        unset.copy(STACKS_START + 0x30, 0x7000, false);
        unset.store(STACKS_START + 0x11, 1);
        let mut bytes: Bytes = [0x10, 0x11, 0x12, 0x20, 0x30].map(wrong).into();
        bytes.get_mut(&(STACKS_START + 0x12)).unwrap().chance = false;
        deeper(&mut bytes, STACKS_START..STACKS_START + 0x40, &unset);
        let is: Vec<Is> = bytes.values().map(|b| b.is).collect();
        use Is::*;
        assert_eq!(is, [Cleared, Wrong, Wrong, Wrong, Wrong]);
    }

    #[test]
    fn a_lifts_stack_may_go_only_so_much_lower() {
        let low = 0x1000;
        let mut bytes: Bytes = [low - DEEPER - 1, low - DEEPER, low - 1].map(wrong).into();
        deeper(
            &mut bytes,
            STACKS_START..STACKS_START + low,
            &Unset::default(),
        );
        assert_eq!(passed(&bytes), [low - DEEPER, low - 1]);
    }

    /// The ROM stores the 0 that is there, by an instruction and by the two
    /// fills of the BIOS.
    #[test]
    fn a_store_counts_whatever_was_there() {
        let code: [u16; 15] = [
            0x2003, // mov r0, #3
            0x0600, // lsl r0, #24
            0x2100, // mov r1, #0
            0x7041, // strb r1, [r0, #1]
            0x1d01, // add r1, r0, #4
            0x2201, // mov r2, #1
            0x0612, // lsl r2, #24
            0x3202, // add r2, #2
            0xdf0b, // swi CpuSet: two halfwords
            0x3110, // add r1, #16
            0x3a01, // sub r2, #1
            0xdf0c, // swi CpuFastSet: a word, so eight
            0x46c0, // nop
            0xe7fe, // b .
            0x0000,
        ];
        let mut rom = vec![];
        rom.extend(0xe28f_0001u32.to_le_bytes()); // add r0, pc, #1
        rom.extend(0xe12f_ff10u32.to_le_bytes()); // bx r0
        rom.extend([0; 4]); // what pc is past
        rom.truncate(8);
        rom.extend(code.iter().flat_map(|w| w.to_le_bytes()));
        rom.resize(0x200, 0);
        let mut g = crate::game::boot(rom);
        let (mut opened, mut unset) = (BTreeSet::new(), Unset::default());
        g.run_frame_debug(&mut Opens {
            stacks: &Stacks {
                tasks: vec![],
                known: Known::default(),
            },
            opened: &mut opened,
            unset: &mut unset,
            was: [0; 3],
        });
        assert!(g.fault.is_none());
        let set = (0..64).filter(|&i| unset.pass(STACKS_START + i, true).is_none());
        let want: Vec<u32> = [1, 4, 5, 6, 7].into_iter().chain(20..52).collect();
        assert_eq!(set.collect::<Vec<_>>(), want);
    }

    /// What the ROM cleared and stored, once it ran this, in ARM code.
    fn after_arm(code: &[u32]) -> Unset {
        let mut rom: Vec<u8> = code.iter().flat_map(|w| w.to_le_bytes()).collect();
        rom.resize(0x200, 0);
        let mut g = crate::game::boot(rom);
        let mut unset = Unset::default();
        g.run_frame_debug(&mut Opens {
            stacks: &Stacks {
                tasks: vec![],
                known: Known::default(),
            },
            opened: &mut BTreeSet::new(),
            unset: &mut unset,
            was: [0; 3],
        });
        assert!(g.fault.is_none(), "{:?}", g.fault);
        unset
    }

    /// A game may clear its memory by the BIOS's own call for it, and call the
    /// BIOS from ARM code.
    #[test]
    fn what_the_bios_resets_is_cleared() {
        const LAST: u32 = STACKS_START + 0x7dff;
        let is = |unset: &Unset, a: u32| [true, false].map(|chance| unset.pass(a, chance));
        let cleared = [Some(Is::Cleared), None];
        let never = [Some(Is::Deeper); 2];
        let reset = |flags: u32, call: u32| {
            after_arm(&[0xe3a0_0000 | flags, call, 0xeaff_fffe]) // mov r0, #flags; swi; b .
        };
        let all = reset(2, 0xef01_0000);
        assert_eq!(is(&all, STACKS_START), cleared);
        assert_eq!(is(&all, LAST), cleared);
        assert_eq!(is(&all, LAST + 1), never);
        // Other memory's, and one whose condition doesn't hold: swieq.
        assert_eq!(is(&reset(0x1d, 0xef01_0000), LAST), never);
        assert_eq!(is(&reset(2, 0x0f01_0000), LAST), never);
        // CpuSet from ARM code.
        let set = after_arm(&[
            0xe3a0_0403, // mov r0, #0x03000000
            0xe280_1010, // add r1, r0, #16
            0xe3a0_2001, // mov r2, #1
            0xef0b_0000, // swi CpuSet: a halfword
            0xeaff_fffe, // b .
        ]);
        let at = |i| is(&set, STACKS_START + i);
        assert_eq!(
            [at(15), at(16), at(17), at(18)],
            [never, [None; 2], [None; 2], never]
        );
    }

    /// A case's RAM of so many frames, from the ROM's lowest sp up.
    fn seen(compared: usize, low_sp: u32, words: usize) -> Seen {
        Seen {
            compared,
            skip: Some(Skip { low_sp, words }),
            ..Seen::default()
        }
    }

    #[test]
    fn what_is_not_compared_is_never_the_same() {
        let all = seen(100, 0, 0);
        assert_eq!(all.line(100), "the same");
        let line = "the same to frame 100, not compared in the last 20 frames";
        assert_eq!(all.line(120), line);
        assert_eq!(Seen::default().line(120), "not compared");
        let wrong = Seen {
            wrong: Some((7, String::new())),
            ..all
        };
        assert_eq!(wrong.line(100), "wrong first 7");
        let line = "wrong first 7, not compared in the last 20 frames";
        assert_eq!(wrong.line(120), line);
    }

    #[test]
    fn all_the_cases_say_what_they_left_out() {
        let mut all = All::default();
        all.add("a", 100, &seen(100, 0x0300_7e00, 9));
        let mut wrong_one = seen(40, 0x0300_0100, 3);
        wrong_one.bytes = [wrong(0x20)].into();
        all.add("b", 100, &wrong_one);
        let said = all.report(&Known::default(), &SourceMap::default());
        let lines: Vec<&str> = said.lines().collect();
        assert_eq!(
            lines[0],
            "RAM compared in 140 frames, in every one of 1 cases; NOT compared in 60 frames of \
             1: b 60"
        );
        // One sp for something else leaves most of it out, and it shows.
        assert_eq!(
            lines[1],
            "RAM left out at most: 0x03000100..0x03007ff0 (32496 bytes), from the ROM's lowest \
             sp, and 9 words of tasks' stacks (lowest in b)"
        );
        assert!(
            said.contains("0x03000020 1 bytes") && said.contains("WRONG"),
            "{said}"
        );
    }

    #[test]
    fn the_rom_tells_what_a_byte_is() {
        use Is::*;
        assert_eq!(found([1, 1, 1, 1]), None);
        assert_eq!(found([1, 1, 1, J]), None);
        // Nobody sets it, here or there. A local of no frame is junk in both
        // builds.
        assert_eq!(found([2, J, 1, J]), Some((Left, false)));
        assert_eq!(found([1, J, 1, J]), Some((Left, true)));
        assert_eq!(found([J, J, 1, J]), Some((Left, false)));
        // The ROM sets it: the lift lost that, also where nothing shows.
        assert_eq!(found([2, J, 1, 1]), Some((Wrong, false)));
        assert_eq!(found([1, J, 1, 1]), Some((Wrong, true)));
        assert_eq!(found([2, 2, 1, 1]), Some((Wrong, false)));
        // The ROM stores what is the same as junk.
        assert_eq!(found([2, J, J, J]), Some((Wrong, false)));
        // Another of junk's bytes is from elsewhere.
        assert_eq!(found([2, J, 1, JUNK[1]]), Some((Wrong, false)));
        // No junk comes: a store is too wide.
        assert_eq!(found([2, 2, 1, J]), Some((Unproven, false)));
        // It is worked out from a local that nobody set.
        assert_eq!(found([2, 3, 1, 3]), Some((Wrong, false)));
        assert_eq!(found([1, 3, 1, 3]), Some((Wrong, true)));
    }

    /// The ROM sets half of a local and copies all of it. Of a lift that
    /// loses the store, the half that was set is found.
    #[test]
    fn a_lost_store_is_found() {
        let code: [u32; 8] = [
            0xe24d_d008, // sub sp, sp, #8
            0xe3a0_1007, // mov r1, #7
            0xe1cd_10b0, // strh r1, [sp]
            0xe59d_2000, // ldr r2, [sp]
            0xe3a0_3403, // mov r3, #0x03000000
            0xe583_2000, // str r2, [r3]
            0xe92d_0002, // push {r1}
            0xeaff_fffe, // b .
        ];
        let mut rom: Vec<u8> = code.iter().flat_map(|w| w.to_le_bytes()).collect();
        rom.resize(0x200, 0);
        let mut g = crate::game::boot(rom);
        let sp = g.cpu.r[13];
        g.run_frame_debug(&mut Opens {
            stacks: &Stacks {
                tasks: vec![],
                known: Known::default(),
            },
            opened: &mut BTreeSet::new(),
            unset: &mut Unset::default(),
            was: [0; 3],
        });
        assert!(g.fault.is_none());
        let rom = &g.bus.iwram[..4];
        assert_eq!(rom, [7, 0, JUNK[2], JUNK[3]]);
        // What a push opens it also sets.
        assert_eq!(g.cpu.r[13], sp - 12);
        assert_eq!(g.bus.read32(sp - 12), 7);
        assert_eq!(g.bus.read32(sp - 4), u32::from_le_bytes(JUNK));
        let (was, stale) = ([7, 0, 1, 2], [3, 4, 5, 6]);
        let wrong = |lift: [u8; 4], filled: [u8; 4]| {
            let mut bytes = Bytes::new();
            compare(
                &mut bytes,
                1,
                [&lift, &filled, &was, rom],
                &Known::default(),
            );
            let wrong = bytes.values().map(|b| b.wrong.is_some());
            wrong.collect::<Vec<_>>()
        };
        let set = [7, 0, JUNK[2], JUNK[3]];
        assert_eq!(wrong([7, 0, 5, 6], set), [false, false]);
        assert_eq!(wrong(stale, JUNK), [true, true, false, false]);
        // Also where what was there before is what should have been stored.
        assert_eq!(wrong(was, JUNK), [true, true, false, false]);
    }

    #[test]
    fn a_tasks_stack_is_one() {
        let none = Stacks::parse("").unwrap();
        let tasks = "[[stack]]\nstart = 0x0203bf00\nend = 0x02040000\nwhy = \"tasks\"\n";
        let tasks = Stacks::parse(tasks).unwrap();
        let low = 0x0300_7d00;
        for (a, without, with) in [
            (0x0203_beff, false, false),
            (0x0203_bf00, false, true),
            (0x0203_ffff, false, true),
            (0x0300_0000, false, false),
            (low - 1, false, false),
            (low, true, true),
            (STACKS_END, false, false),
        ] {
            let opened = (0x0203_bf00..0x0204_0000).step_by(4).collect();
            let has = |s: &Stacks| s.have(a, low, &opened);
            assert_eq!((has(&none), has(&tasks)), (without, with), "{a:#x}");
        }
        // Of one that no task opened nothing is left out.
        assert!(!tasks.have(0x0203_bf00, low, &BTreeSet::new()));
        // What one instruction opens is all in one.
        for (to, from, without, with) in [
            (0x0203_bff0, 0x0203_c000, false, true),
            (0x0203_bef0, 0x0203_bf10, false, false),
            (0x0300_7e00, 0x0300_7e10, true, true),
            (0x0300_7e00, 0x0300_8000, false, false),
        ] {
            let has = |s: &Stacks| s.hold(to, from);
            assert_eq!((has(&none), has(&tasks)), (without, with), "{to:#x}");
        }
    }

    /// Going on in another task's stack opens nothing between the two.
    #[test]
    fn a_task_opens_its_own_stack_only() {
        let code: [u32; 7] = [
            0xe3a0_d781, // mov sp, #0x02040000
            0xe92d_0003, // push {r0, r1}
            0xe24d_d008, // sub sp, sp, #8
            0xe24d_0c01, // sub r0, sp, #0x100
            0xe1a0_d000, // mov sp, r0
            0xe52d_1004, // str r1, [sp, #-4]!
            0xeaff_fffe, // b .
        ];
        let mut rom: Vec<u8> = code.iter().flat_map(|w| w.to_le_bytes()).collect();
        rom.resize(0x200, 0);
        let mut g = crate::game::boot(rom);
        let task = 0x0203_f000..0x0204_0000;
        let stacks = Stacks {
            tasks: vec![task],
            known: Known::default(),
        };
        let mut opened = BTreeSet::new();
        g.run_frame_debug(&mut Opens {
            stacks: &stacks,
            opened: &mut opened,
            unset: &mut Unset::default(),
            was: [0; 3],
        });
        assert!(g.fault.is_none());
        let want = [
            0x0203_feec,
            0x0203_fff0,
            0x0203_fff4,
            0x0203_fff8,
            0x0203_fffc,
        ];
        assert_eq!(opened, want.into());
    }

    #[test]
    fn a_byte_wrong_in_one_frame_is_wrong() {
        let j = JUNK[0];
        let mut bytes = Bytes::new();
        compare(&mut bytes, 1, [&[2], &[j], &[1], &[j]], &Known::default());
        compare(&mut bytes, 2, [&[2], &[2], &[1], &[1]], &Known::default());
        compare(&mut bytes, 3, [&[2], &[j], &[1], &[j]], &Known::default());
        let b = bytes[&0x0200_0000];
        assert_eq!(b.wrong, Some((2, [2, 2, 1, 1])));
        // What is wrong first is told, not what comes first in memory.
        compare(
            &mut bytes,
            1,
            [&[1, 2], &[j, 2], &[1, 1], &[j, 1]],
            &Known::default(),
        );
        assert_eq!(first_wrong(&bytes).unwrap().0, 1);
        bytes.remove(&0x0200_0001);
        assert_eq!(first_wrong(&bytes).unwrap().0, 2);
        let mut all = BTreeMap::new();
        add(&mut all, &bytes);
        let fine = Byte {
            is: Is::Left,
            wrong: None,
            ..b
        };
        add(&mut all, &BTreeMap::from([(0x0200_0000, fine)]));
        assert_eq!(all[&0x0200_0000], (2, Is::Wrong, false));
        let said = report(&all, &Known::default(), &SourceMap::default());
        assert!(said.contains("RAM: 1 bytes aren't the ROM's"), "{said}");
        assert!(said.contains("store), 0 not proven, 1 wrong"), "{said}");
        let line = "0x02000000 1 bytes, no variable, in 2 cases: WRONG";
        assert!(said.contains(line), "{said}");
    }

    #[test]
    fn bytes_of_one_store_are_one_line() {
        use Is::*;
        let is = [(0, Left), (1, Left), (2, Left), (5, Left), (7, Unproven)];
        let all = is.map(|(a, is)| (0x0200_0010 + a, (1, is, a == 5)));
        let known: Known = toml::from_str(
            "[[leftover]]\nstart = 0x02000010\nend = 0x02000012\nfrom = \"copy's local\"\n\
             [[leftover]]\nstart = 0x02000017\nend = 0x02000018\nfrom = \"another's\"\n",
        )
        .unwrap();
        let said = report(&all.into(), &known, &SourceMap::default());
        let lines: Vec<&str> = said.lines().collect();
        assert_eq!(
            lines[0],
            "RAM: 4 bytes aren't the ROM's and 1 could be others: 4 a local's that nobody set, \
             the ROM neither (2 by a known store), 1 not proven, 0 wrong"
        );
        assert!(lines[2].contains("0x02000010 2 bytes") && lines[2].ends_with("copy's local"));
        assert!(lines[3].contains("0x02000012 1 bytes") && lines[3].ends_with("not known"));
        assert!(lines[4].contains("0x02000015 1 bytes") && lines[4].contains("by chance"));
        assert!(lines[5].contains("0x02000017 1 bytes") && lines[5].ends_with("not proven"));
    }
}
