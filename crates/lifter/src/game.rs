//! A game: its code, each function's decoded blocks, and what is known of
//! them. Everything the levels ask about another function, a global or a
//! type, they ask here.

use crate::arm::Handed;
use crate::build::Swi;
use crate::callers::Devices;
use crate::consts::Consts;
use crate::facts::{By, Facts, Said, Spot, Thing, Type, file::Doc, file::read_type};
use crate::inputs::Rng;
use crate::mem::Mem;
use crate::proto::Proto;
use crate::value::{At, Bin, Fun, Op, Par, Sig, Term, To, V, W};
use crate::whole;
pub use crate::word::pointer;
use analysis::discovery::Discovery;
use armv4t::decode::{Instr, Reg};
use codegen::func::{Ctx, ExitInfo, Func, GBlock, Plan, build_func, exits};
use codegen::names::{Kind, SourceMap, files_for, sha1_hex};
use codegen::saves::{Summaries, Summary, summarize};
use codegen::types::Ty;
use rayon::prelude::*;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;

pub struct Game {
    pub rom: &'static [u8],
    pub ctx: &'static Ctx<'static>,
    /// Code that the game copies to work RAM and jumps to there
    /// ([`Game::join`]).
    pub copies: &'static [Copied],
    /// Whether the BIOS divides for the game. That changes what the BIOS's
    /// memory reads as, and a printed division doesn't.
    pub bios_divides: bool,
    /// Every function's blocks, by key (its address, with the Thumb bit).
    pub blocks: &'static BTreeMap<u32, Func>,
    pub sums: &'static Summaries,
    /// The names files' names and everyone's layouts of structs.
    pub map: SourceMap,
    /// Who says what about names and types.
    pub facts: Facts,
    /// How each function is called.
    pub sigs: BTreeMap<u32, Sig>,
    /// The same by what its code and its callers' show, no word of anyone
    /// else's in it, nor of the values': what the check holds `sigs` to.
    pub code: BTreeMap<u32, Sig>,
    /// Those someone wrote by hand for the program, by address.
    pub by_hand: BTreeSet<u32>,
    /// The functions called by name.
    pub called: BTreeSet<u32>,
    /// Those whose address is stored ([`crate::callers::held`]).
    pub held: BTreeSet<u32>,
    /// The registers that a function reads as they came though nobody passes
    /// anything there ([`crate::odd::unpassed`]).
    pub nobodys: BTreeSet<(u32, At)>,
    /// The loads of a half from an address that may be odd, of each function
    /// ([`crate::parity`]).
    pub odds: BTreeMap<u32, BTreeSet<u32>>,
    /// The arguments whose narrow type all callers bear out
    /// ([`crate::callers::borne`]).
    pub borne: BTreeSet<(u32, usize)>,
    /// What is surely the address of none.
    pub memory: crate::callers::Memory,
    /// The devices it hands the addresses of around.
    pub devices: Devices,
    /// The functions that divide, and how.
    pub divides: BTreeMap<u32, Bin>,
    /// The bits a function's result can have, where not all.
    pub bits: BTreeMap<u32, u32>,
    /// How far past each pointer it is given a function surely gets
    /// ([`crate::frame::reach`]).
    pub reach: BTreeMap<u32, Vec<u32>>,
    /// The waiting loops that no rule finds ([`crate::waits`]).
    pub spins: Vec<u32>,
    /// Every function as values, or why not ([`Game::settle`] makes them).
    pub values: BTreeMap<u32, Result<Fun, String>>,
    /// How many arguments a call through this field or global passes.
    pub slots: BTreeMap<String, usize>,
    /// What is read with its sign at an offset of a struct where nobody has
    /// said what is there.
    pub signed: BTreeSet<(String, u32, W)>,
    /// The types of numbers with names.
    pub consts: Consts,
    /// The structs and unions whose fields share bytes.
    pub parts: BTreeSet<String>,
    /// The functions that have nothing to do with the console: no memory but
    /// tables in the cartridge, and no call to one that has.
    pub quiet: BTreeSet<u32>,
    /// The functions that may not come back: the program can be told to end
    /// wherever time passes.
    pub stops: BTreeSet<u32>,
    /// Every rule has been through them once ([`Game::settle`]), so that what
    /// a function reads of its arguments is known.
    pub through: bool,
    /// Nothing ended the rounds that carry what functions show but their limit:
    /// how many functions were to be built again then. Those may call others
    /// in another way than these are now.
    pub unsettled: Option<usize>,
    /// What in the facts files couldn't be read.
    pub wrong: Vec<String>,
    objects: std::sync::OnceLock<HashMap<Ty, Vec<Object>>>,
    /// What in the cartridge anything has the address of.
    mentioned: std::sync::OnceLock<BTreeSet<u32>>,
    mute: std::sync::OnceLock<Option<(u32, usize)>>,
}

/// Objects of a type that the game has: where, how many in a row, and how far
/// apart.
pub type Object = (u32, u32, u32);

/// The libgcc routines that divide, by name.
fn division(name: &str) -> Option<Bin> {
    Some(match name.trim_start_matches('_') {
        "divsi3" => Bin::SDiv,
        "udivsi3" => Bin::UDiv,
        "modsi3" => Bin::SRem,
        "umodsi3" => Bin::URem,
        _ => return None,
    })
}

/// How a function goes back to its caller, where that shows whether it gives
/// anything: agbcc and GCC pop the return address into r0 if r0 is free, and
/// into another register if there is a result in it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Out {
    /// Over r0, every time.
    OverR0,
    /// Past it, some time.
    PastR0,
    /// It doesn't show: by `bx lr`, say.
    Unsaid,
}

impl Out {
    fn of(f: &Func) -> Out {
        let way = |b: &GBlock| match b.insns[..] {
            [
                ..,
                (
                    _,
                    Instr::Block {
                        load: true,
                        rn: Reg::Sp,
                        regs,
                        ..
                    },
                ),
                (_, Instr::Bx { rm, .. }),
            ] if regs == 1 << rm as u16 => Some(if rm == Reg::R0 {
                Out::OverR0
            } else {
                Out::PastR0
            }),
            [.., (_, Instr::Bx { rm: Reg::Lr, .. })] => Some(Out::Unsaid),
            _ => None,
        };
        let all: Vec<Out> = f.blocks.values().filter_map(way).collect();
        if all.contains(&Out::PastR0) {
            Out::PastR0
        } else if !all.is_empty() && all.iter().all(|o| *o == Out::OverR0) {
            Out::OverR0
        } else {
            Out::Unsaid
        }
    }
}

/// Whether register `n` of r0-r3 (or r12, as 4) comes back as it was, by
/// every way there is.
fn kept(s: &Summary, n: usize) -> bool {
    let e = s.exit[n];
    s.returns && !s.stopped && e.entry && !e.def && !e.clob
}

/// The register a function gives its result in: r0, but where code written by
/// hand leaves that alone, and one caller or more reads another.
fn result(s: &Summary) -> usize {
    let read = |&n: &usize| {
        let e = s.exit[n];
        e.def && !e.clob && s.read_after >> n & 1 != 0 && s.read_by.contains_key(&(n as u8))
    };
    let other = (2..4).rev().find(read);
    other.filter(|_| kept(s, 0)).unwrap_or(0)
}

/// Whether someone reads a function's result.
fn read(s: &Summary) -> bool {
    result(s) > 0 || s.results & 1 != 0
}

/// How many words a function can give back, by its code: those it leaves in
/// r0 and, if somebody reads it, r1.
fn leaves(s: &Summary, out: Out) -> u8 {
    let read = s.results as u8 & 1;
    if result(s) > 0 {
        return 1;
    }
    if s.lr_left & 1 != 0 || out == Out::OverR0 {
        0
    } else if s.results & s.defines() & 2 != 0
        && !s.exit[1].entry
        && (read != 0 || s.read_by.contains_key(&1))
    {
        // A remainder may be all that anyone reads of two: then some
        // instruction does, or r1 is only what was left there, as it also is
        // where some way out leaves it as it came.
        2
    } else {
        read | s.exit[0].def as u8
    }
}

/// Whether r0 only ever holds, where `f` returns, what it had there for a use
/// of its own: an address it stored to, a number it compared.
fn scratch(f: &Fun) -> bool {
    let live = f.live();
    let mut used = BTreeSet::new();
    for (v, op) in f.ops.iter().enumerate() {
        match op {
            Op::Phi(_) | Op::Copy(_) => {}
            // It only hands them on.
            Op::Sel(c, ..) if live[v] => used.extend([*c]),
            _ if live[v] => used.extend(op.uses()),
            _ => {}
        }
    }
    let mut todo = vec![];
    for b in f.live_blocks() {
        match &f.blocks[b].term {
            Term::Leave(_, regs, _) => todo.push(regs[0]),
            t => used.extend(t.uses()),
        }
    }
    // What is used is what it was handed on from.
    let mut on: Vec<V> = used.iter().copied().collect();
    while let Some(v) = on.pop() {
        let from = match &f.ops[v] {
            Op::Phi(a) => a.iter().map(|x| x.1).collect(),
            Op::Copy(a) => vec![*a],
            Op::Sel(_, a, b) => vec![*a, *b],
            _ => continue,
        };
        on.extend(from.into_iter().filter(|&v| used.insert(v)));
    }
    let consts: BTreeSet<u32> = used.iter().filter_map(|&v| f.konst(v)).collect();
    let mut seen = BTreeSet::new();
    while let Some(v) = todo.pop() {
        if !seen.insert(v) {
            continue;
        }
        match &f.ops[v] {
            Op::Phi(a) => todo.extend(a.iter().map(|x| x.1)),
            Op::Copy(a) => todo.push(*a),
            Op::Sel(_, a, b) => todo.extend([*a, *b]),
            Op::Const(c) if consts.contains(c) => {}
            _ if used.contains(&v) => {}
            _ => return false,
        }
    }
    true
}

/// Code that the game copies to work RAM.
pub struct Copied {
    /// Where the cartridge has it.
    from: u32,
    /// Where it runs, and its bytes.
    at: u32,
    code: &'static [u8],
    ctx: Ctx<'static>,
}

impl Copied {
    fn has(&self, a: u32) -> bool {
        (self.at..self.at + self.code.len() as u32).contains(&(a & !1))
    }
}

fn copies(rom: &'static [u8], disc: &Discovery) -> Vec<Copied> {
    let all = analysis::discovery::overlays(rom, disc)
        .into_iter()
        .map(|o| {
            let from = (o.src & 0x01ff_ffff) as usize;
            let code = &rom[from..from + o.len as usize];
            Copied {
                from: o.src,
                at: o.dst,
                code,
                ctx: Ctx::at(o.dst, code, leak(o.disc)),
            }
        });
    all.collect()
}

/// Gives each function the code in work RAM that it jumps to, as if it were
/// written after it: m4a's mixer goes on there with its frame as it is, and
/// comes back to who called the function. What the code there calls of itself
/// are functions like any others. What is only jumped to there is then none
/// where the cartridge has it, as nobody calls it; gives those.
fn join(ctx: &Ctx<'static>, copies: &[Copied], blocks: &mut BTreeMap<u32, Func>) -> Vec<u32> {
    let copy = |k: u32| copies.iter().find(|c| c.has(k) && c.ctx.is_code(k));
    let (mut called, mut joined) = (vec![], BTreeSet::new());
    for f in blocks.values_mut() {
        called.extend(go_on(ctx, &copy, f, &mut joined));
    }
    let mut calls = BTreeSet::new();
    while let Some(k) = called.pop() {
        calls.insert(k);
        if let Some(c) = copy(k).filter(|_| !blocks.contains_key(&k)) {
            let mut f = build_func(&c.ctx, k);
            called.extend(go_on(ctx, &copy, &mut f, &mut joined));
            blocks.insert(k, f);
        }
    }
    let there = |k: &u32| copy(*k).map(|c| k - c.at + c.from);
    joined.difference(&calls).filter_map(there).collect()
}

/// Whether a function asks the BIOS to divide, where the cartridge has it.
fn divides_there(ctx: &Ctx, f: &Func) -> bool {
    let here = |b: &&GBlock| ctx.is_code(b.block.start | b.block.thumb as u32);
    f.blocks.values().filter(here).any(|b| {
        let swi = |e: &ExitInfo| matches!(e.plan, Plan::Swi { .. });
        let mut all = exits(ctx, b).into_iter().filter(swi);
        all.any(|e| crate::word::bios_divides(ctx.read_swi(e.at, b.block.thumb)).is_some())
    })
}

/// Where a function goes by a call or a jump, as far as its code says.
fn goes_to(ctx: &Ctx, f: &Func) -> BTreeSet<u32> {
    let all = f.blocks.values().flat_map(|b| exits(ctx, b));
    let to = all.filter_map(|e| match e.plan {
        Plan::Static(t) | Plan::Rekey(t) | Plan::Call { target: t, .. } => Some(t),
        Plan::Dynamic { target, .. } => target,
        _ => None,
    });
    to.collect()
}

/// Of the starts that `copied` gave discovery: those `joined` to who jumps
/// there, and where only they go, if it was no function `before`.
fn nobodys_copies(
    joined: &[u32],
    copied: &[u32],
    before: &BTreeSet<u32>,
    goes: &BTreeMap<u32, BTreeSet<u32>>,
) -> BTreeSet<u32> {
    let mut out = BTreeSet::new();
    let mut todo: Vec<u32> = (joined.iter().copied())
        .filter(|k| copied.contains(k))
        .collect();
    while let Some(k) = todo.pop() {
        if !before.contains(&k)
            && let Some(to) = goes.get(&k)
            && out.insert(k)
        {
            todo.extend(to);
        }
    }
    loop {
        let others = goes.iter().filter(|(k, _)| !out.contains(*k));
        let wanted: BTreeSet<u32> = others.flat_map(|(_, to)| to).copied().collect();
        let n = out.len();
        out.retain(|k| !wanted.contains(k));
        if out.len() == n {
            return out;
        }
    }
}

/// The same as [`join`] for one function; gives whom it calls, and adds where it jumps to
/// to `joined`.
fn go_on<'a>(
    ctx: &'a Ctx<'static>,
    copy: &dyn Fn(u32) -> Option<&'a Copied>,
    f: &mut Func,
    joined: &mut BTreeSet<u32>,
) -> Vec<u32> {
    let mut called = vec![];
    let mut todo: Vec<u32> = f.blocks.keys().copied().collect();
    while let Some(k) = todo.pop() {
        let here = copy(k).map_or(ctx, |c| &c.ctx);
        for e in exits(here, &f.blocks[&k]) {
            let to = match e.plan {
                Plan::Static(t) | Plan::Rekey(t) => t,
                Plan::Call { target, .. }
                | Plan::Dynamic {
                    ret: Some(_),
                    target: Some(target),
                    ..
                } => {
                    called.push(target);
                    continue;
                }
                Plan::Dynamic {
                    ret: None,
                    target: Some(t),
                    ..
                } => t,
                _ => continue,
            };
            if let Some(c) = copy(to).filter(|_| !f.blocks.contains_key(&to)) {
                joined.insert(to);
                let more = build_func(&c.ctx, to).blocks;
                todo.extend(more.keys());
                f.blocks.extend(more);
            }
        }
    }
    called
}

fn leak<T>(x: T) -> &'static T {
    Box::leak(Box::new(x))
}

impl Game {
    /// `names`: the folder of names files. `facts`: the game's facts files.
    pub fn load(rom: &Path, names: &Path, facts: Option<&Path>) -> Result<Game, String> {
        let err = |e: std::io::Error| e.to_string();
        let rom = std::fs::read(rom).map_err(|e| format!("{}: {e}", rom.display()))?;
        let sha = sha1_hex(&rom);
        let mut texts = Vec::new();
        for p in files_for(names, &sha).map_err(err)? {
            texts.push(std::fs::read_to_string(&p).map_err(err)?);
        }
        let doc = match facts {
            Some(d) => Doc::folder(d, &sha).map_err(err)?,
            None => Doc::default(),
        };
        Game::of(rom, texts, doc)
    }

    /// The same from what is in memory.
    pub fn of(rom: Vec<u8>, names: Vec<String>, doc: Doc) -> Result<Game, String> {
        let rom: &'static [u8] = Box::leak(rom.into_boxed_slice());
        let (mut jumps, mut starts) = (BTreeMap::new(), vec![]);
        loop {
            let g = Game::with(rom, &names, &doc, &jumps, &starts)?;
            let more = crate::tables::found(&g);
            if more.keys().all(|at| jumps.contains_key(at)) {
                return Ok(g);
            }
            jumps.extend(more);
            // Nobody else goes to some of them, so nobody saw that they are
            // code; there may be more tables there.
            let to = jumps.values().flatten().copied();
            starts.extend(to.filter(|&t| !g.ctx.is_code(t)));
            starts.sort();
            starts.dedup();
        }
    }

    /// `jumps`: where those go that discovery can't tell of; `starts`: which
    /// of these only they go to.
    fn with(
        rom: &'static [u8],
        names: &[String],
        doc: &Doc,
        jumps: &BTreeMap<u32, Vec<u32>>,
        starts: &[u32],
    ) -> Result<Game, String> {
        let sha = sha1_hex(rom);
        let texts: Vec<&str> = names.iter().map(String::as_str).collect();
        let decomp = SourceMap::from_texts(&sha, &texts)?;
        let mut facts = Facts::default();
        let (map, wrong) = doc.clone().meet(&sha, &texts, decomp.clone(), &mut facts)?;
        let mut disc = codegen::pass_cache::discover(rom, starts);
        // A game's code in RAM is the same as where the cartridge has it, and
        // who calls it there finds it by that (crates/console). What goes to
        // EWRAM is a program of its own (Emerald sends two over the cable),
        // which `overlays` doesn't read either.
        let iwram = |k: &u32| {
            let mut of = disc.copies.iter().filter(|c| (c.0..c.0 + c.2).contains(k));
            of.any(|c| c.1 >> 24 == 3)
        };
        let mut copied = disc.copied_code();
        copied.retain(iwram);
        let before: BTreeSet<u32> = disc.funcs.keys().copied().collect();
        if !copied.is_empty() {
            disc = codegen::pass_cache::discover(rom, &[starts, &copied].concat());
        }
        let disc: &Discovery = leak(disc);
        let mut ctx = (Ctx::new(rom, disc).with_library())
            .with_jumps(jumps.iter().map(|(a, t)| (*a, &t[..])));
        // Code inside a function that a far jump's `bl` goes to is no
        // function, unless some word may be a pointer to it.
        let parts = &disc.rec.parts;
        let held: BTreeSet<u32> = (rom.par_windows(4))
            .map(|w| u32::from_le_bytes(w.try_into().unwrap()))
            .filter(|w| parts.contains(w))
            .collect();
        ctx.entries
            .retain(|k| !parts.contains(k) && !starts.contains(k) || held.contains(k));
        let ctx: &Ctx = leak(ctx);
        let fs: Vec<Func> = (ctx.entries.par_iter())
            .map(|&e| build_func(ctx, e))
            .collect();
        let sums = leak(summarize(ctx, &fs));
        let mut blocks: BTreeMap<u32, Func> = fs.into_iter().map(|f| (f.entry, f)).collect();
        let goes = blocks.iter().map(|(&k, f)| (k, goes_to(ctx, f))).collect();
        let copies = leak(copies(rom, disc));
        let joined = join(ctx, copies, &mut blocks);
        for k in nobodys_copies(&joined, &copied, &before, &goes) {
            blocks.remove(&k);
        }
        let blocks = leak(blocks);
        let bios_divides = blocks.values().any(|f| divides_there(ctx, f));
        let mut g = Game {
            rom,
            ctx,
            copies,
            bios_divides,
            blocks,
            sums,
            map,
            facts,
            sigs: BTreeMap::new(),
            code: BTreeMap::new(),
            by_hand: BTreeSet::new(),
            called: (sums.by_entry.values())
                .flat_map(|s| s.callees.iter().copied())
                .collect(),
            held: crate::callers::held(rom, blocks),
            nobodys: BTreeSet::new(),
            odds: BTreeMap::new(),
            borne: BTreeSet::new(),
            devices: Devices::default(),
            memory: Default::default(),
            divides: BTreeMap::new(),
            bits: BTreeMap::new(),
            reach: BTreeMap::new(),
            spins: ctx.spin_list().to_vec(),
            values: BTreeMap::new(),
            slots: BTreeMap::new(),
            signed: BTreeSet::new(),
            consts: Consts::default(),
            parts: BTreeSet::new(),
            quiet: BTreeSet::new(),
            stops: BTreeSet::new(),
            through: false,
            unsettled: None,
            wrong,
            objects: Default::default(),
            mentioned: Default::default(),
            mute: Default::default(),
        };
        if let Some(at) = crate::waits::no_loop(&g) {
            return Err(format!("spins.toml: no branch goes back at {at:#010x}"));
        }
        g.decompilation(&decomp);
        let twice = g.facts.one_name_each(g.map.types.keys().cloned());
        g.wrong.extend(twice);
        for &k in g.blocks.keys() {
            let s = g.sign(k);
            g.sigs.insert(k, s);
            g.code.insert(k, g.code_sign(k));
        }
        g.no_scratch();
        g.hand_back();
        g.stack_params();
        g.divides = g.dividers();
        g.consts = Consts::of(&g);
        let all = g.map.types.keys();
        g.parts = all.filter(|n| whole::in_parts(&g, n)).cloned().collect();
        Ok(g)
    }

    /// What the names files say, into the store.
    fn decompilation(&mut self, d: &SourceMap) {
        let by = By::Decompilation;
        // A static inside a function is `name.12` to the C compiler.
        let name = |n: &str| Said {
            is: Some(n.replace('.', "_")),
            by,
            sure: 100,
            why: String::new(),
        };
        for (k, i) in &d.functions {
            self.facts.say_name(Thing::Func(k & !1), name(&i.name));
        }
        for (a, i) in &d.data {
            let at = Thing::Spot(Spot::Global(*a));
            self.facts.say_name(at, name(&i.name));
        }
        for (s, t) in &d.types {
            let size = Said {
                is: Some(t.size),
                by,
                sure: 100,
                why: String::new(),
            };
            self.facts.say_size(s, size);
            let mut seen = BTreeSet::new();
            for f in &t.fields {
                let Ok(ty) = read_type(&self.map, &f.ty) else {
                    continue;
                };
                let at = match f.bits {
                    _ if t.kind == "union" => Spot::Member(s.clone(), f.name.clone()),
                    None => Spot::Field(s.clone(), f.off),
                    Some((lo, n)) => Spot::Bits(s.clone(), f.off, lo, n),
                };
                if seen.insert(at.clone()) {
                    self.facts.say(at, Some(ty), by, "");
                }
            }
        }
        for k in self.blocks.keys() {
            let Some(p) = self.proto(k) else { continue };
            let f = k & !1;
            let takes = Said {
                is: Some(p.params.len()),
                by,
                sure: 100,
                why: String::new(),
            };
            self.facts.say_takes(f, takes);
            for (n, p) in p.params.iter().enumerate() {
                let t = p.c.as_ref().and_then(|c| read_type(&self.map, c).ok());
                self.facts.say(Spot::Param(f, n), t, by, "");
                let at = Thing::Spot(Spot::Param(f, n));
                self.facts.say_name(at, name(&p.name));
            }
            let t = read_type(&self.map, &p.ret_c).ok();
            self.facts.say(Spot::Returns(f), t, by, "");
        }
    }

    fn proto(&self, k: &u32) -> Option<Proto> {
        let p = self.map.functions.get(k)?.proto.as_deref()?;
        Proto::read(&self.map, p)
    }

    /// How `k` is called: as its prototype or a fact says, or else as its
    /// code reads and leaves the registers.
    fn sign(&self, k: u32) -> Sig {
        let sum = self.sums.get(k);
        let takes = self.facts.takes(k & !1);
        let given = takes.is_some();
        let n = takes
            .or(sum.map(|s| 8 - self.reads(k, s).leading_zeros() as usize))
            .unwrap_or(0);
        let ret = self.told(k).or(sum.map(|s| self.gives(k, s))).unwrap_or(0);
        Sig {
            name: self.name(k).unwrap_or(format!("f_{:08x}", k & !1)),
            params: (0..n).map(|i| self.par(k, i)).collect(),
            gives: self.places(k, ret),
            given,
        }
    }

    /// Where `k` leaves `n` words.
    fn places(&self, k: u32, n: u8) -> Vec<At> {
        match (n, self.sums.get(k).map_or(0, result)) {
            (1, r) => vec![At::Reg(r as u8)],
            _ => (0..n).map(At::Reg).collect(),
        }
    }

    /// How many words the type has that someone says `k` returns.
    fn said(&self, k: u32) -> Option<u8> {
        crate::proto::returned(&self.map, &self.returns(k)?.c)
    }

    /// The same, where whoever says so is right whatever the code shows.
    pub fn words(&self, k: u32) -> Option<u8> {
        self.said(k)
            .filter(|_| self.facts.settled(&Spot::Returns(k & !1)))
    }

    /// How many words `k` gives back, where someone says: whatever its code
    /// shows, unless who says so is trusted less than that.
    fn told(&self, k: u32) -> Option<u8> {
        if let Some(n) = self.words(k) {
            return Some(n);
        }
        let n = self.said(k)?;
        // That nobody reads a result says nothing against one; that its code
        // leaves none does, and so does who reads one of nothing.
        let s = self.sums.get(k)?;
        let has = leaves(s, Out::of(&self.blocks[&k]));
        let fits = if n == 0 { s.results & 1 == 0 } else { has > 0 };
        fits.then_some(n)
    }

    /// A function that ends in a jump to another gives what that one
    /// leaves: what is read of the one is the other's to give, though
    /// nobody reads it there.
    fn hand_back(&mut self) {
        let jumps: Vec<(u32, u32)> = (self.blocks.par_iter())
            .flat_map_iter(|(&k, f)| {
                let all = f.blocks.values().flat_map(|b| exits(self.ctx_at(b.key), b));
                all.filter_map(move |e| match e.plan {
                    Plan::Static(t) | Plan::Rekey(t) => Some(t),
                    Plan::Dynamic {
                        ret: None, target, ..
                    } => target,
                    _ => None,
                })
                .filter(|t| !f.blocks.contains_key(t) && self.blocks.contains_key(t))
                .map(move |t| (k, t))
                .collect::<Vec<_>>()
            })
            .collect();
        // A call whose result is returned, on some path.
        let returned: Vec<(u32, u32)> = (self.sums.by_entry.iter())
            .flat_map(|(&k, s)| {
                s.forwards
                    .get(&0)
                    .into_iter()
                    .flatten()
                    .map(move |&t| (k, t))
            })
            .filter(|(_, t)| self.code.get(t).is_some_and(|c| !c.gives.is_empty()))
            .collect();
        let mut again = true;
        while std::mem::take(&mut again) {
            for &(k, t) in &returned {
                let from = self.sigs[&k].gives.len();
                let void = self.facts.settled(&Spot::Returns(t & !1));
                let t = self.sigs.get_mut(&t).unwrap();
                if from > 0 && t.gives.is_empty() && !t.given && !void {
                    t.gives = vec![At::Reg(0)];
                    again = true;
                }
            }
            for &(k, t) in &jumps {
                let leaves = self.sums.get(t).map_or(0, |s| s.defines());
                let nothing = self.facts.settled(&Spot::Returns(t & !1));
                for (sigs, told) in [(&mut self.sigs, nothing), (&mut self.code, false)] {
                    let n = (sigs[&k].gives.len() as u8).min((!leaves).trailing_zeros() as u8);
                    let t = sigs.get_mut(&t).unwrap();
                    if (t.gives.len() as u8) < n && !t.given && !told {
                        t.gives = (0..n).map(At::Reg).collect();
                        again = true;
                    }
                }
            }
        }
    }

    /// The argument registers `k` makes something of. One that gives back a
    /// register where a path left it alone gives back its argument.
    fn reads(&self, k: u32, s: &Summary) -> u8 {
        let r = result(s);
        let as_it_came = s.exit[r].entry && s.exit[r].def && self.gives(k, s) > 0;
        s.params & 15 | (as_it_came as u8) << r
    }

    /// How many words `k` gives back, where nobody says.
    fn gives(&self, k: u32, s: &Summary) -> u8 {
        let out = Out::of(&self.blocks[&k]);
        let n = leaves(s, out);
        if n == 1 && out != Out::PastR0 && self.unread(k) {
            return 0;
        }
        n
    }

    /// The register `k` gives its result in, if it gives one.
    pub fn result(&self, k: u32) -> usize {
        self.sums.get(k).map_or(0, result)
    }

    /// The registers of r0-r3 and r12 that are as they were after a call of
    /// `k`. Only code written by hand knows of them ([`Fun::by_hand`]).
    pub fn kept(&self, k: u32) -> Vec<usize> {
        let Some(s) = self.sums.get(k) else {
            return vec![];
        };
        let all = [0, 1, 2, 3, 12].into_iter().enumerate();
        all.filter(|x| kept(s, x.0)).map(|x| x.1).collect()
    }

    /// Whether everything that calls `k` calls it by name, and reads no
    /// result.
    pub fn unread(&self, k: u32) -> bool {
        let read = self.sums.get(k).is_none_or(read);
        // The console starts the game at its first word, and reads nothing.
        let start = k == 0x0800_0000;
        start || !read && self.called.contains(&k) && !self.held.contains(&k)
    }

    /// Whether `k` may be called through a pointer, and not only by the machine.
    fn by_pointer(&self, k: u32) -> bool {
        self.held.contains(&k) && matches!(crate::mode::of(self, k), Ok(None))
    }

    /// Whether `k` may be called through a pointer and makes nothing for r0 that
    /// its code shows: what it leaves there, such as its own argument, is a
    /// leftover, and the verdict of who reads that says so ([`Game::mute`]).
    pub fn silent(&self, k: u32) -> bool {
        let out = Out::of(&self.blocks[&k]);
        let makes = |s: &Summary| s.returns && leaves(s, out) > 0;
        let ends = |f: &Fun| {
            let mut all = f.live_blocks().map(|b| &f.blocks[b].term);
            all.any(|t| matches!(t, Term::Ret(_)))
        };
        out != Out::OverR0
            && self.by_pointer(k)
            && !self.sums.get(k).is_some_and(makes)
            && self
                .values
                .get(&k)
                .is_some_and(|f| f.as_ref().is_ok_and(ends))
    }

    /// Of the functions that may be called through a pointer, the first that
    /// leaves something in r0 and is said to give nothing, and how many do.
    pub fn mute(&self) -> Option<(u32, usize)> {
        *self.mute.get_or_init(|| {
            let gives =
                |k: &u32, s: &BTreeMap<u32, Sig>| s.get(k).is_some_and(|s| !s.gives.is_empty());
            let all = self.held.iter();
            let leaves = |k: &u32| gives(k, &self.code) || self.silent(*k);
            let mut all = all.filter(|k| leaves(k) && !gives(k, &self.sigs));
            let first = all.next()?;
            Some((*first, 1 + all.count()))
        })
    }

    /// Takes back the results that only show in what is left in r0, and are
    /// only what was there for another use.
    fn no_scratch(&mut self) {
        let shown = |k: u32| {
            let read = self.sums.get(k).is_none_or(read);
            read || self.by_pointer(k) || Out::of(&self.blocks[&k]) == Out::PastR0
        };
        let none: Vec<u32> = (self.sigs.par_iter())
            .filter(|(k, s)| s.gives.len() == 1 && !s.given && !shown(**k))
            .filter(|(k, _)| !self.facts.settled(&Spot::Returns(**k & !1)))
            .filter(|(k, _)| {
                crate::build::build(self, **k, false, &Default::default())
                    .is_ok_and(|f| scratch(&f))
            })
            .map(|(k, _)| *k)
            .collect();
        for k in none {
            self.sigs.get_mut(&k).unwrap().gives.clear();
        }
    }

    fn code_sign(&self, k: u32) -> Sig {
        let sum = self.sums.get(k);
        let params = sum.map_or(0, |s| self.reads(k, s));
        let par = |i: u32| Par {
            name: format!("a{i}"),
            at: At::Reg(i as u8),
            bits: if params >> i & 1 != 0 { !0 } else { 0 },
        };
        Sig {
            name: format!("f_{:08x}", k & !1),
            params: (0..8 - params.leading_zeros()).map(par).collect(),
            gives: self.places(k, sum.map_or(0, |s| leaves(s, Out::of(&self.blocks[&k])))),
            given: false,
        }
    }

    /// The functions called like a library's division, where the code does
    /// divide: a name alone may be wrong.
    fn dividers(&self) -> BTreeMap<u32, Bin> {
        let named = self.blocks.keys().filter_map(|&k| {
            let name = self.facts.name(&Thing::Func(k & !1))?;
            Some((k, division(name)?))
        });
        let named: Vec<(u32, Bin)> = named.collect();
        if named.is_empty() {
            return BTreeMap::new();
        }
        let mut mem = Mem::new(self.rom);
        let mut does = |k: u32, o: Bin| {
            let mut r = Rng(k as u64);
            (0..32).all(|n| {
                // Of all sizes, both signs, and a few that divide evenly.
                let (a, b) = (r.word() >> (r.word() % 32), r.word() >> (r.word() % 32));
                let a = if n % 3 == 0 { a.wrapping_neg() } else { a };
                let b = if n % 5 == 0 { b.wrapping_neg() } else { b }.max(1);
                let got =
                    crate::arm::callee(&mut mem, k, &[a, b], &Handed::default(), &mut 400_000);
                mem.reset();
                got.ok().map(|x| x[0]) == crate::simp::eval_bin(o, a, b)
            })
        };
        named.into_iter().filter(|&(k, o)| does(k, o)).collect()
    }

    fn par(&self, k: u32, i: usize) -> Par {
        let at = Thing::Spot(Spot::Param(k & !1, i));
        Par {
            name: self.facts.name(&at).map_or(format!("a{i}"), String::from),
            at: At::arg(i),
            bits: !0,
        }
    }

    /// A function's stack parameters are the words it loads above its entry
    /// sp, where no prototype says.
    fn stack_params(&mut self) {
        let found: Vec<(u32, usize)> = (self.blocks.par_iter())
            .filter_map(|(&k, _)| {
                let f = crate::build::build(self, k, false, &Default::default()).ok()?;
                let n = crate::frame::incoming(&f);
                (n > 0).then_some((k, n))
            })
            .collect();
        for (k, n) in found {
            let code = self.code.get_mut(&k).unwrap();
            for i in code.params.len()..4 {
                code.params.push(Par {
                    name: String::new(),
                    at: At::arg(i),
                    bits: 0,
                });
            }
            for i in 4..4 + n {
                let (name, at) = (format!("a{i}"), At::arg(i));
                code.params.push(Par { name, at, bits: !0 });
            }
            if self.sigs[&k].given {
                continue;
            }
            let have = self.sigs[&k].params.len();
            let more: Vec<Par> = (have..4 + n).map(|i| self.par(k, i)).collect();
            self.sigs.get_mut(&k).unwrap().params.extend(more);
        }
    }

    // ---- what the levels ask ----

    pub fn is_by_hand(&self, k: u32) -> bool {
        self.by_hand.contains(&(k & !1))
    }

    /// A function's name, by its key.
    pub fn name(&self, k: u32) -> Option<String> {
        if let Some(s) = self.sigs.get(&k) {
            return Some(s.name.clone());
        }
        self.facts
            .name(&Thing::Func(k & !1))
            .filter(|_| self.blocks.contains_key(&k) || self.map.functions.contains_key(&k))
            .map(String::from)
    }
    /// A global's, which may be where ARM code starts too: that the code
    /// there is called something says nothing of the global.
    pub fn global_name(&self, a: u32) -> Option<String> {
        self.facts
            .name(&Thing::Spot(Spot::Global(a)))
            .map(String::from)
    }

    /// What someone called a struct, or one of an enum's values.
    pub fn type_name(&self, t: &str) -> Option<&str> {
        self.facts.name(&Thing::Type(t.into()))
    }
    pub fn value_name(&self, e: &str, c: u32) -> Option<&str> {
        self.facts.name(&Thing::Value(e.into(), c))
    }

    /// The function with this name or address.
    pub fn find(&self, name: &str) -> Option<u32> {
        let at = |a: u32| [a | 1, a].into_iter().find(|k| self.blocks.contains_key(k));
        let hex = name.strip_prefix("0x").or_else(|| name.strip_prefix("f_"));
        if let Some(a) = hex.and_then(|h| u32::from_str_radix(h, 16).ok()) {
            return at(a);
        }
        if let Some((Kind::Func, k)) = self.map.resolve(name) {
            return Some(k);
        }
        self.facts.names().find_map(|(t, n)| match t {
            Thing::Func(a) if n.is.as_deref() == Some(name) => at(*a),
            _ => None,
        })
    }

    /// The type of a parameter, a result, ..: `None` if nobody knows.
    pub fn ty(&self, at: Spot) -> Option<&Type> {
        self.facts.ty(&at)
    }
    pub fn param(&self, k: u32, n: usize) -> Option<&Type> {
        self.facts.ty(&Spot::Param(k & !1, n))
    }
    pub fn returns(&self, k: u32) -> Option<&Type> {
        self.facts.ty(&Spot::Returns(k & !1))
    }

    /// Who says what is at `s`: of a global without a fact, its declaration
    /// in the names files.
    pub fn who(&self, s: &Spot) -> By {
        let of = self.facts.said(s).filter(|t| t.is.is_some());
        match (of, s) {
            (Some(t), _) => t.by,
            (None, Spot::Global(a)) if self.datum(*a).is_some() => By::Decompilation,
            _ => By::Width,
        }
    }

    /// Where the global starts that somebody says something of besides a type
    /// and that is at address `c`, or the datum that holds it.
    pub fn global_at(&self, c: u32) -> Option<u32> {
        let at = Thing::Spot(Spot::Global(c));
        let said = self.facts.said_name(&at).is_some() || self.facts.about(&at).is_some();
        said.then_some(c).or_else(|| Some(self.datum(c)?.0))
    }

    /// The datum that holds address `c`: where it starts, and its type.
    pub fn datum(&self, c: u32) -> Option<(u32, Ty)> {
        if let Some((a, t)) = self.facts.global_under(c)
            && let Some(ty) = &t.ty
            && c - a < self.size(ty)
        {
            return Some((a, ty.clone()));
        }
        if !pointer(c) {
            return None;
        }
        self.map.typed.global_at(c).map(|(a, t)| (a, t.clone()))
    }

    /// What in the cartridge a word of it, somebody's name or a fact has the
    /// address of.
    pub fn mentioned(&self) -> &BTreeSet<u32> {
        self.mentioned.get_or_init(|| {
            let words = self.rom.as_chunks::<4>().0.iter();
            let words = words.map(|w| u32::from_le_bytes(*w));
            let named = self.map.typed.globals().map(|g| g.0);
            let of = |t: &Thing| match t {
                Thing::Spot(Spot::Global(a)) => Some(*a),
                _ => None,
            };
            let called = self.facts.names().filter_map(|n| of(n.0));
            let types = self.facts.types().filter_map(|t| match t.0 {
                Spot::Global(a) => Some(*a),
                _ => None,
            });
            let all = words.chain(named).chain(called).chain(types);
            all.filter(|a| matches!(a >> 24, 8 | 9)).collect()
        })
    }

    pub fn size(&self, t: &Ty) -> u32 {
        self.map.typed.size(t)
    }

    /// The globals that are a `t` or several.
    pub fn objects(&self, t: &Ty) -> &[Object] {
        let all = self.objects.get_or_init(|| {
            let mut all: HashMap<Ty, Vec<Object>> = HashMap::new();
            for (a, t) in self.map.typed.globals() {
                all.entry(t.clone()).or_default().push((a, 1, 0));
                if let Ty::Array(e, n) = t {
                    let of = all.entry((**e).clone()).or_default();
                    of.push((a, *n, self.map.typed.size(e)));
                }
            }
            all
        });
        all.get(t).map_or(&[], |v| v)
    }

    /// The type of the field at `o` of struct `s`, whose layout says `t`:
    /// what a rule found a plain word to be.
    pub fn field(&self, s: &str, o: u32, t: &Ty) -> Ty {
        match self.facts.ty(&Spot::Field(s.into(), o)) {
            Some(Type { ty: Some(new), .. }) if *t == Ty::U32 && self.size(new) == 4 => new.clone(),
            _ => t.clone(),
        }
    }

    /// What is known of the code at `a`, which may be in work RAM.
    pub fn ctx_at(&self, a: u32) -> &Ctx<'static> {
        let c = self.copies.iter().find(|c| c.has(a));
        c.map_or(self.ctx, |c| &c.ctx)
    }
    /// Whether there is code at `a` that is printed: in the cartridge, which
    /// a function that runs as a copy takes for its own place, or in what the
    /// game copies to work RAM.
    pub fn runs_there(&self, a: u32) -> bool {
        let code = |c: &Ctx| [a & !3, a & !1 | 1].iter().any(|&k| c.is_code(k));
        code(self.ctx) || self.copies.iter().any(|c| c.has(a) && code(&c.ctx))
    }

    /// The code of `k` that is in work RAM: where, and its bytes.
    pub fn copied(&self, k: u32) -> Option<(u32, &'static [u8])> {
        let c = (self.copies.iter()).find(|c| self.blocks[&k].blocks.keys().any(|b| c.has(*b)))?;
        Some((c.at, c.code))
    }

    pub fn word(&self, a: u32) -> Option<u32> {
        let o = a.checked_sub(0x0800_0000)? as usize;
        Some(u32::from_le_bytes(self.rom.get(o..o + 4)?.try_into().ok()?))
    }

    /// The division a libgcc routine does.
    pub fn division(&self, k: u32) -> Option<Bin> {
        self.divides.get(&k).copied()
    }

    /// The bits `v` can have, as far as the function it comes from says.
    pub fn narrow(&self, f: &Fun, v: V) -> u32 {
        match &f.ops[v] {
            Op::Call(To::Fn(k), _) => self.bits.get(k).copied().unwrap_or(!0),
            _ => !0,
        }
    }
}
