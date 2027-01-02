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
    fmt::Write as _,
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
    /// Whether `a` is in one, where the lowest in IWRAM was at `low_sp`. What
    /// a task never `opened` of its own is memory like any other.
    fn have(&self, a: u32, low_sp: u32, opened: &BTreeSet<u32>) -> bool {
        let task = |s: &Range<u32>| s.contains(&a) && opened.contains(&(a & !3));
        (low_sp..STACKS_END).contains(&a) || self.tasks.iter().any(task)
    }
}

/// A byte: the lift's, the filled one's, the ROM's, the filled ROM's.
type Held = [u8; 4];

/// A frame, and a byte in it.
type Seen = (usize, Held);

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
    /// From a local that nobody set, here and in the ROM.
    Left,
    /// From one in the ROM, and not the ROM's: nothing shows what it is here.
    Unproven,
    Wrong,
}

impl Is {
    /// Whether it is no fault only because a lift can't do as the ROM does.
    fn let_pass(self) -> bool {
        matches!(self, Is::Goes | Is::Register | Is::Deeper)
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
    wrong: Option<Seen>,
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
    /// pc, sp and the cpsr, before the instruction that runs.
    was: [u32; 3],
}

impl Watch for Opens<'_> {
    fn access(&mut self, _: Access) {}
}

impl Debugger<Pad> for Opens<'_> {
    fn before(&mut self, g: &mut Game) {
        self.was = [g.cpu.pc, g.cpu.r[13], g.cpu.cpsr];
    }
    fn watching(&self) -> bool {
        false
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
    /// Nothing more is looked at once a picture, a sound or a stop shows that
    /// one went another way, and how, if it was one of these two.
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
        self.over |=
            lift.0.picture() != rom.0.picture() || lift.1 != rom.1 || lift.0.chip() != rom.0.chip();
        if self.over {
            return;
        }
        if let Err(why) = self.beside(n, keys, [lift, rom]) {
            self.over = true;
            self.wrong = Some((n, format!("{why} in frame {n}")));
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
        if self.filled.take_sound().as_ref() != Some(rom.1) {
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

    /// The bytes that differ outside the stacks, whose lowest in IWRAM was at
    /// `low_sp` in the ROM, and what is wrong first, if anything, and in which
    /// frame.
    pub fn end(mut self, low_sp: u32) -> (Bytes, Option<(usize, String)>) {
        self.bytes
            .retain(|&a, _| !self.stacks.have(a, low_sp, &self.opened));
        deeper(&mut self.bytes, self.filled.low_sp()..low_sp, &self.unset);
        let wrong = first_wrong(&self.bytes).into_iter().chain(self.wrong);
        let wrong = wrong.min_by_key(|w| w.0);
        (self.bytes, wrong)
    }
}

/// IWRAM as the ROM had it first, and where it was ever something else.
#[derive(Default)]
struct Unset {
    first: Vec<u8>,
    set: Vec<bool>,
}

impl Unset {
    fn frame(&mut self, iwram: &[u8]) {
        if self.first.is_empty() {
            self.first = iwram.to_vec();
            self.set = vec![false; iwram.len()];
        }
        for ((set, was), now) in self.set.iter_mut().zip(&self.first).zip(iwram) {
            *set |= was != now;
        }
    }
    fn has(&self, a: u32) -> bool {
        let at = a.wrapping_sub(STACKS_START) as usize;
        self.set.get(at).is_some_and(|set| !set)
    }
}

/// A lift opens all of a function's frame as it starts, which the ROM's may
/// do after a call, so its stack can go lower. What differs there, in
/// `below`, is no fault where the ROM never set anything.
fn deeper(bytes: &mut Bytes, below: Range<u32>, unset: &Unset) {
    for (&a, b) in bytes.range_mut(below.start.min(below.end)..below.end) {
        if unset.has(a) {
            (b.is, b.wrong) = (Is::Deeper, None);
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

/// All the cases' bytes, a line for each run of them from one place.
pub fn report(cases: &BTreeMap<u32, Of>, known: &Known, map: &SourceMap) -> String {
    let count = |of: &dyn Fn(u32, &Of) -> bool| cases.iter().filter(|c| of(*c.0, c.1)).count();
    let of = |is: Is| count(&|_, c| c.1 == is);
    let chance = count(&|_, c| c.2 && !c.1.let_pass());
    let passed = count(&|_, c| c.1.let_pass());
    let named = count(&|a, c| c.1 == Is::Left && known.from(a).is_some());
    let mut out = format!(
        "RAM: {} bytes aren't the ROM's and {chance} could be others: {} a local's that nobody \
         set, the ROM neither ({named} by a known store), {} not proven, {} wrong\n\
         RAM let pass: {} bytes of where tasks go on, {} of registers nobody set, {} on the \
         lift's stack below the ROM's\n",
        cases.len() - chance - passed,
        of(Is::Left),
        of(Is::Unproven),
        of(Is::Wrong),
        of(Is::Goes),
        of(Is::Register),
        of(Is::Deeper),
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
pub fn add(all: &mut BTreeMap<u32, Of>, case: &Bytes) {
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

    #[test]
    fn a_lifts_stack_may_go_lower_where_the_rom_sets_nothing() {
        let mut unset = Unset::default();
        unset.frame(&[0; 32]);
        let mut ram = [0; 32];
        ram[17] = 5;
        unset.frame(&ram);
        unset.frame(&[0; 32]);
        let b = Byte {
            chance: true,
            is: Is::Wrong,
            wrong: Some((1, [0, J, 0, 0])),
        };
        let at = |i: u32| STACKS_START + i;
        let mut bytes: Bytes = [15, 16, 17, 23, 24].map(|i| (at(i), b)).into();
        deeper(&mut bytes, at(16)..at(24), &unset);
        let passed = bytes.iter().filter(|b| b.1.is == Is::Deeper);
        let passed: Vec<u32> = passed.map(|b| *b.0).collect();
        // Not below it, not what the ROM set for a while, not the ROM's own.
        assert_eq!(passed, [at(16), at(23)]);
        assert_eq!(first_wrong(&bytes).unwrap().0, 1);
        // A build that doesn't say how low it went lets nothing pass.
        let mut bytes: Bytes = [(at(16), b)].into();
        deeper(&mut bytes, u32::MAX..at(24), &unset);
        assert_eq!(bytes[&at(16)].is, Is::Wrong);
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
