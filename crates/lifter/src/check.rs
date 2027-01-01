//! Checking a level against the ARM interpreter: the same inputs, the same
//! calls with the same arguments and memory, the same end.

use crate::facts::Type;
use crate::game::{Game, pointer};
use crate::mem::Mem;
use crate::value::{Fun, Op, Sig, Term, To, V, W};
use armv4t::interp::Cpu;
use codegen::types::Ty;
use rayon::prelude::*;
use std::collections::{BTreeMap, BTreeSet, HashMap};

pub struct Rng(pub u64);
impl Rng {
    pub fn word(&mut self) -> u32 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        (z ^ (z >> 31)) as u32
    }
    pub fn below(&mut self, n: usize) -> usize {
        (self.word() as usize) % n.max(1)
    }
    pub fn one<T: Copy>(&mut self, v: &[T]) -> T {
        v[self.below(v.len())]
    }
}

/// A call one side made.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Event {
    /// The function's key, or `0x1000_0000 | n` for BIOS call `n`.
    pub to: u32,
    pub args: Vec<u32>,
    pub mem: BTreeMap<u32, u8>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct End {
    pub ret: Vec<u32>,
    pub mem: BTreeMap<u32, u8>,
}

/// Why a run can't be compared.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Bad {
    Steps,
    Other(&'static str),
}

pub const SP: u32 = 0x0300_7d00;
pub const SENTINEL: u32 = 0x00ff_ff00;
const STEPS: usize = 60_000;

/// What a run starts from, and what its calls do.
#[derive(Clone)]
pub struct Input {
    pub params: Vec<u32>,
    /// Bytes changed from the base state.
    pub pokes: Vec<(u32, W, u32)>,
    pub seed: u64,
    /// Run callees for real, in the interpreter (else they give made-up
    /// results and change what the function read).
    pub real: bool,
}

pub struct Checker<'a> {
    pub w: &'a Game,
    pub f: &'a Fun,
    pub dict: Vec<u32>,
    /// RAM the function loads, found by its first runs.
    pub hot: BTreeSet<(u32, W)>,
    pub own: BTreeMap<u32, u32>,
}

/// One side's calls so far.
pub struct Trace {
    pub events: Vec<Event>,
    pub skip: std::ops::Range<u32>,
    /// Memory's writes up to the last call.
    pub from: usize,
}

impl Trace {
    pub fn from(&self) -> usize {
        self.from
    }
}

impl<'a> Checker<'a> {
    pub fn new(w: &'a Game, f: &'a Fun) -> Checker<'a> {
        let mut dict = vec![
            0,
            1,
            2,
            3,
            4,
            7,
            8,
            0x10,
            0x7f,
            0x80,
            0xff,
            0x7fff,
            0x8000,
            0xffff,
            0xffff_ffff,
            0x8000_0000,
        ];
        let live = f.live();
        for (v, op) in f.ops.iter().enumerate() {
            if live[v]
                && let Op::Const(c) = op
            {
                if (0x0200_0000..0x0a00_0000).contains(c) {
                    continue;
                }
                dict.extend([*c, c.wrapping_add(1), c.wrapping_sub(1)]);
            }
        }
        for b in f.live_blocks() {
            if let Term::Switch(_, c, _) = &f.blocks[b].term {
                dict.extend(c.iter().map(|c| c.0));
            }
        }
        dict.sort();
        dict.dedup();
        let own = w.blocks[&f.key]
            .blocks
            .values()
            .map(|b| (b.key & !1, b.end))
            .collect();
        Checker {
            w,
            f,
            dict,
            hot: BTreeSet::new(),
            own,
        }
    }

    /// This checker, running another form of its function.
    pub fn with(&'a self, f: &'a Fun) -> Checker<'a> {
        Checker {
            w: self.w,
            f,
            dict: self.dict.clone(),
            hot: self.hot.clone(),
            own: self.own.clone(),
        }
    }

    pub fn of(self, w: &'a Game) -> Checker<'a> {
        Checker { w, ..self }
    }

    fn is_own(&self, pc: u32) -> bool {
        self.own
            .range(..=pc)
            .next_back()
            .is_some_and(|(_, e)| pc < *e)
    }

    pub fn skip(&self) -> std::ops::Range<u32> {
        let n = self.f.sig.params.len().saturating_sub(4) as u32;
        0x0300_6000..SP + 4 * n
    }

    /// The start state in `mem`.
    pub fn enter(&self, mem: &mut Mem, i: &Input) {
        mem.salt = i.seed as u32;
        for &(a, w, v) in &i.pokes {
            mem.store(w, a, v);
        }
        for (n, &p) in i.params.iter().enumerate().skip(4) {
            mem.store(W::W, SP + 4 * (n as u32 - 4), p);
        }
    }

    pub fn trace(&self) -> Trace {
        Trace {
            events: vec![],
            skip: self.skip(),
            from: 0,
        }
    }

    /// A call: noted, then answered. Both sides come here, so the `n`th
    /// call gets the same answer on both.
    pub fn answer(
        &self,
        t: &mut Trace,
        mem: &mut Mem,
        i: &Input,
        to: u32,
        args: Vec<u32>,
        sp: u32,
    ) -> Result<(u32, u32), Bad> {
        let n = t.events.len();
        if n > 300 || mem.undo.len() > 400_000 {
            return Err(Bad::Steps);
        }
        if let Some(d) = self.w.division(to) {
            return match crate::simp::eval_bin(d, args[0], args[1]) {
                Some(x) => Ok((x, 0xdead_0001)),
                None => Err(Bad::Other("divides by zero")),
            };
        }
        t.events.push(Event {
            to,
            args: args.clone(),
            mem: mem.changed(t.from, &t.skip),
        });
        t.from = mem.undo.len();
        if to >> 24 == 0x10 {
            return bios(mem, to as u8, &args);
        }
        if i.real {
            return self.run_real(mem, to, &args, sp);
        }
        let mut r = Rng(i.seed ^ (n as u64) << 32 ^ to as u64);
        let sig = self.w.sigs.get(&to);
        // Out parameters.
        let forms = self
            .w
            .map
            .functions
            .get(&to)
            .is_some_and(|i| !i.forms.is_empty());
        if let Some(s) = sig.filter(|_| !forms) {
            for (k, (_, &a)) in s.params.iter().zip(&args).enumerate() {
                // A form that passes fewer mustn't shift the others' luck.
                let mut r = Rng(i.seed ^ (n as u64) << 32 ^ (k as u64 + 1) << 40 ^ to as u64);
                let Some(to) = self.w.param(to, k).and_then(Type::to) else {
                    continue;
                };
                if !(0x0200_0000..0x0400_0000).contains(&a) || r.word() & 1 == 0 {
                    continue;
                }
                for o in 0..self.w.size(to).min(64) {
                    let v = if r.word() & 3 == 0 {
                        r.word() as u8
                    } else {
                        r.one(&self.dict) as u8
                    };
                    mem.put(a + o, v);
                }
            }
        }
        // It may change what the function reads again.
        for &(a, w) in &self.hot {
            if r.word() & 15 == 0 && !pointer(mem.load(w, a)) {
                let v = r.one(&self.dict);
                mem.store(w, a, v);
            }
        }
        let mut v = match r.below(4) {
            0 => r.word(),
            _ => r.one(&self.dict),
        };
        if let Some(t) = self.w.returns(to) {
            v = self.of_type(&mut r, t, v);
        }
        // What the analysis of that function proved.
        v &= self.w.bits.get(&to).copied().unwrap_or(!0);
        Ok((v, r.word()))
    }

    /// `v` as a function returning C type `ty` leaves it in r0.
    fn of_type(&self, r: &mut Rng, ty: &Type, v: u32) -> u32 {
        if ty.c.contains('*') {
            return self.pointer_to(r, ty);
        }
        if ty.c.starts_with("bool") {
            return (r.word() >> 7) & 1;
        }
        match ty.ty {
            Some(Ty::U8) => v & 0xff,
            Some(Ty::U16) => v & 0xffff,
            Some(Ty::I8) => v as i8 as i32 as u32,
            Some(Ty::I16) => v as i16 as i32 as u32,
            _ => v,
        }
    }

    pub fn pointer_to(&self, r: &mut Rng, ty: &Type) -> u32 {
        let scratch = 0x0200_4000 + (r.word() % 0x800) * 0x40;
        let Some(to) = ty.to() else {
            return if ty.c.contains("(*)(") {
                0x0800_0401 + (r.word() & 0xff) * 4
            } else {
                scratch
            };
        };
        // An object of that type the game has.
        let mut have = vec![];
        for (a, t) in self.w.map.typed.globals() {
            if t == to {
                have.push((a, 1, 0));
            } else if let Ty::Array(e, n) = t
                && **e == *to
            {
                have.push((a, *n, self.w.map.typed.size(e)));
            }
        }
        if have.is_empty() || r.word() & 3 == 0 {
            return scratch;
        }
        let (a, n, s) = r.one(&have);
        a + s * (r.word() % n.max(1))
    }

    /// The ARM code itself.
    pub fn reference(&self, mem: &mut Mem, i: &Input) -> Result<(Trace, End), Bad> {
        let mut t = self.trace();
        self.enter(mem, i);
        let mut r = Rng(i.seed ^ 0x55);
        let mut cpu = Cpu {
            cpsr: 0x3f,
            ..Cpu::default()
        };
        for x in cpu.r.iter_mut() {
            *x = r.word();
        }
        for (n, &p) in i.params.iter().enumerate().take(4) {
            cpu.r[n] = p;
        }
        cpu.r[13] = SP;
        cpu.r[14] = SENTINEL | 1;
        let saved = cpu.r;
        let thumb = self.f.key & 1 != 0;
        if !thumb {
            cpu.cpsr &= !0x20;
        }
        cpu.pc = self.f.key & !1;
        for _ in 0..STEPS {
            let at = cpu.pc;
            // A BIOS call is answered here, not taken.
            let raw = if cpu.thumb() {
                mem.load(W::H, at)
            } else {
                mem.load(W::W, at)
            };
            let swi = if cpu.thumb() {
                (raw >> 8 == 0xdf).then_some(raw as u8)
            } else {
                (raw >> 24 == 0xef).then_some((raw >> 16) as u8)
            };
            if let Some(n) = swi {
                let a = cpu.r[..4].to_vec();
                let (x, _) = self.answer(&mut t, mem, i, 0x1000_0000 | n as u32, a, cpu.r[13])?;
                if matches!(n, 8..=10) {
                    cpu.r[0] = x;
                }
                for k in [1, 3] {
                    cpu.r[k] = r.word();
                }
                cpu.pc = at + if cpu.thumb() { 2 } else { 4 };
                continue;
            }
            if misaligned(&cpu, raw) {
                return Err(Bad::Other("a misaligned access"));
            }
            cpu.step(mem);
            if cpu.pc == SENTINEL {
                for k in 4..12 {
                    if cpu.r[k] != saved[k] {
                        return Err(Bad::Other("the code changes r4-r11"));
                    }
                }
                if cpu.r[13] != SP {
                    return Err(Bad::Other("the code moves sp"));
                }
                let ret = cpu.r[..self.f.sig.ret as usize].to_vec();
                let mem = mem.changed(t.from, &self.skip());
                return Ok((t, End { ret, mem }));
            }
            let key = cpu.pc | cpu.thumb() as u32;
            let linked = cpu.r[14] & !1 == at + if thumb { 2 } else { 4 };
            if self.is_own(cpu.pc) && !(linked && key == self.f.key) {
                continue;
            }
            // A `bx rN` stub: on to where it goes.
            let to = match self.w.ctx.stub_reg(key) {
                Some(x) => cpu.r[x.index()],
                None => key,
            };
            let mut a = cpu.r[..4].to_vec();
            for k in 0..8 {
                a.push(mem.load(W::W, cpu.r[13] + 4 * k));
            }
            let sp = cpu.r[13];
            let (x, y) = self.answer(&mut t, mem, i, to, a, sp)?;
            for k in [2, 3, 12] {
                cpu.r[k] = r.word();
            }
            cpu.r[0] = x;
            cpu.r[1] = y;
            let back = cpu.r[14];
            cpu.r[14] = r.word();
            cpu.cpsr = (cpu.cpsr & 0x0fff_ffff) | r.word() & 0xf000_0000;
            if back & !1 == SENTINEL {
                cpu.pc = SENTINEL;
                // A tail call's callee returned for us.
                if cpu.r[13] != SP {
                    return Err(Bad::Other("the code moves sp"));
                }
                let ret = cpu.r[..self.f.sig.ret as usize].to_vec();
                let mem = mem.changed(t.from, &self.skip());
                return Ok((t, End { ret, mem }));
            }
            cpu.pc = back & !1;
            cpu.cpsr = (cpu.cpsr & !0x20) | (back & 1) << 5;
        }
        Err(Bad::Steps)
    }

    /// Run function `to` for real.
    fn run_real(&self, mem: &mut Mem, to: u32, args: &[u32], sp: u32) -> Result<(u32, u32), Bad> {
        let mut cpu = Cpu {
            cpsr: 0x1f | (to & 1) << 5,
            ..Cpu::default()
        };
        for (k, x) in cpu.r.iter_mut().enumerate() {
            *x = 0x5a5a_0000 + k as u32;
        }
        let n = self.w.sigs.get(&to).map_or(4, |s| s.params.len());
        let regs = n.min(4).min(args.len());
        cpu.r[..regs].copy_from_slice(&args[..regs]);
        // Below both sides' frames, so that both run it at one place.
        let _ = sp;
        let low = SP - 0x600;
        for (k, &a) in args.iter().enumerate().take(n).skip(4) {
            mem.store(W::W, low + 4 * (k as u32 - 4), a);
        }
        cpu.r[13] = low;
        cpu.r[14] = SENTINEL | 1;
        cpu.pc = to & !1;
        for _ in 0..400_000 {
            let at = cpu.pc;
            if at >> 24 != 8 && at >> 24 != 3 {
                return Err(Bad::Other("a callee runs off"));
            }
            let raw = if cpu.thumb() {
                mem.load(W::H, at)
            } else {
                mem.load(W::W, at)
            };
            let swi = if cpu.thumb() {
                (raw >> 8 == 0xdf).then_some(raw as u8)
            } else {
                (raw >> 24 == 0xef).then_some((raw >> 16) as u8)
            };
            if let Some(n) = swi {
                let a = cpu.r[..4].to_vec();
                let (x, _) = bios(mem, n, &a)?;
                if matches!(n, 8..=10) {
                    cpu.r[0] = x;
                }
                cpu.pc = at + if cpu.thumb() { 2 } else { 4 };
                continue;
            }
            cpu.step(mem);
            if cpu.pc == SENTINEL {
                return Ok((cpu.r[0], cpu.r[1]));
            }
        }
        Err(Bad::Steps)
    }

    /// Inputs for one run.
    pub fn input(&self, r: &mut Rng, mem: &mut Mem, real: bool) -> Input {
        let params = self
            .f
            .sig
            .params
            .iter()
            .enumerate()
            .map(|(n, _)| {
                let v = match r.below(3) {
                    0 => r.word(),
                    1 => r.word() % 16,
                    _ => r.one(&self.dict),
                };
                match self.w.param(self.f.key, n) {
                    Some(t) => self.of_type(r, t, v),
                    None if r.below(3) == 0 => 0x0200_4000 + (r.word() % 0x800) * 0x40,
                    None => v,
                }
            })
            .collect();
        let mut pokes = vec![];
        let hot: Vec<(u32, W)> = self.hot.iter().copied().collect();
        if !hot.is_empty() {
            for _ in 0..r.below(1 + hot.len().min(12)) {
                let (a, w) = r.one(&hot);
                if pointer(mem.load(w, a)) && r.below(12) != 0 {
                    continue;
                }
                let v = if r.below(4) == 0 {
                    r.word()
                } else {
                    r.one(&self.dict)
                };
                pokes.push((a, w, v));
            }
        }
        Input {
            params,
            pokes,
            seed: (r.word() as u64) << 32 | r.word() as u64,
            real,
        }
    }

    /// The value level.
    pub fn values(&self, mem: &mut Mem, i: &Input) -> Result<(Trace, End), Bad> {
        let mut t = self.trace();
        self.enter(mem, i);
        let ret = Values {
            c: self,
            i,
            env: HashMap::new(),
            steps: 0,
        }
        .run(mem, &mut t)?;
        let mem = mem.changed(t.from, &self.skip());
        Ok((t, End { ret, mem }))
    }
}

/// Whether the instruction about to run loads or stores at an address its
/// width doesn't divide: C never does, and the levels assume it.
fn misaligned(cpu: &Cpu, raw: u32) -> bool {
    use armv4t::decode::{Index, Instr, MemSize, Offset, Shift, decode_arm, decode_thumb};
    let i = if cpu.thumb() {
        decode_thumb(raw as u16, cpu.pc)
    } else {
        decode_arm(raw, cpu.pc)
    };
    let reg = |r: armv4t::decode::Reg| {
        if r as usize == 15 {
            cpu.pc
        } else {
            cpu.r[r as usize]
        }
    };
    match i {
        Instr::Load { size, addr, .. } | Instr::Store { size, addr, .. } => {
            let w = match size {
                MemSize::Word => 4,
                MemSize::Half | MemSize::SignedHalf => 2,
                _ => return false,
            };
            if addr.rn as usize == 15 {
                return false;
            }
            let o = match (addr.index, addr.offset) {
                (Index::Post { .. }, _) => 0,
                (_, Offset::Imm(x)) => x as u32,
                (
                    _,
                    Offset::Reg {
                        rm,
                        shift: Shift::Lsl(k),
                        subtract,
                    },
                ) => {
                    let x = reg(rm) << k;
                    if subtract { x.wrapping_neg() } else { x }
                }
                _ => 0,
            };
            reg(addr.rn).wrapping_add(o) % w != 0
        }
        Instr::Block { rn, .. } => reg(rn) % 4 != 0,
        _ => false,
    }
}

/// The BIOS calls that only compute or copy; the rest can't be compared.
fn bios(mem: &mut Mem, n: u8, a: &[u32]) -> Result<(u32, u32), Bad> {
    let a = &[a, &[0; 4]].concat();
    match n {
        8 => Ok(((a[0] as f64).sqrt() as u32, 0)),
        0x0b | 0x0c => {
            let (mut s, mut d, c) = (a[0], a[1], a[2]);
            let word = n == 0x0c || c >> 26 & 1 != 0;
            let w = if word { W::W } else { W::H };
            let mut k = c & 0x1f_ffff;
            if n == 0x0c {
                k = k.div_ceil(8) * 8;
            }
            if k > 0x4000 {
                return Err(Bad::Steps);
            }
            let fill = c >> 24 & 1 != 0;
            for _ in 0..k {
                let v = mem.load(w, s);
                mem.store(w, d, v);
                d = d.wrapping_add(w.bytes());
                if !fill {
                    s = s.wrapping_add(w.bytes());
                }
            }
            Ok((0, 0))
        }
        _ => Err(Bad::Other("a BIOS call this doesn't model")),
    }
}

struct Values<'a> {
    c: &'a Checker<'a>,
    i: &'a Input,
    /// The latest value of each phi and effect.
    env: HashMap<V, u32>,
    steps: usize,
}

impl Values<'_> {
    fn get(&self, v: V, memo: &mut HashMap<V, u32>) -> Result<u32, Bad> {
        if let Some(&x) = self.env.get(&v).or_else(|| memo.get(&v)) {
            return Ok(x);
        }
        let f = self.c.f;
        let mut g = |v: V| self.get(v, memo);
        let x = match &f.ops[v] {
            Op::Const(c) => *c,
            Op::Param(n) => self.i.params.get(*n).copied().unwrap_or(0),
            Op::Sp(o) => SP.wrapping_add(*o as u32),
            Op::Undef(_) => 0xbad0_bad0,
            Op::Copy(a) => g(*a)?,
            Op::Not(a) => !g(*a)?,
            Op::Neg(a) => g(*a)?.wrapping_neg(),
            Op::LNot(a) => (g(*a)? == 0) as u32,
            Op::Bin(o, a, b) => {
                crate::simp::eval_bin(*o, g(*a)?, g(*b)?).ok_or(Bad::Other("divides by zero"))?
            }
            Op::Rel(o, a, b) => crate::simp::eval_rel(*o, g(*a)?, g(*b)?) as u32,
            Op::Sel(c, a, b) => {
                if g(*c)? != 0 {
                    g(*a)?
                } else {
                    g(*b)?
                }
            }
            Op::Bits { v, lo, n, signed } => {
                let x = g(*v)? >> lo & crate::simp::mask(*n);
                if *signed && x >> (n - 1) & 1 != 0 {
                    x | !crate::simp::mask(*n)
                } else {
                    x
                }
            }
            Op::Carry(a, b, c) => {
                armv4t::sem::prim::add_with_carry(g(*a)?, g(*b)?, g(*c)? != 0).1 as u32
            }
            Op::Over(a, b, c) => {
                armv4t::sem::prim::add_with_carry(g(*a)?, g(*b)?, g(*c)? != 0).2 as u32
            }
            Op::Entry(_) | Op::ShCarry { .. } => return Err(Bad::Other("not a value")),
            Op::Load(..) | Op::Store(..) | Op::Call(..) | Op::Phi(_) | Op::Hi(_) => {
                return Err(Bad::Other("read before it is made"));
            }
        };
        memo.insert(v, x);
        Ok(x)
    }

    fn run(&mut self, mem: &mut Mem, t: &mut Trace) -> Result<Vec<u32>, Bad> {
        let f = self.c.f;
        // Each effect's r1, by the call.
        let his: HashMap<V, V> = f
            .ops
            .iter()
            .enumerate()
            .filter_map(|(v, o)| {
                if let Op::Hi(c) = o {
                    Some((*c, v))
                } else {
                    None
                }
            })
            .collect();
        let (mut b, mut from) = (0, usize::MAX);
        loop {
            self.steps += 1;
            if self.steps > STEPS {
                return Err(Bad::Steps);
            }
            let bl = &f.blocks[b];
            let mut next = vec![];
            for &p in &bl.phis {
                let Op::Phi(a) = &f.ops[p] else { continue };
                let v = a
                    .iter()
                    .find(|x| x.0 == from)
                    .ok_or(Bad::Other("a phi with no way in"))?
                    .1;
                next.push((p, self.get(v, &mut HashMap::new())?));
            }
            self.env.extend(next);
            for &e in &bl.effs {
                let mut memo = HashMap::new();
                let x = match &f.ops[e] {
                    Op::Load(w, a) => {
                        let a = self.get(*a, &mut memo)?;
                        mem.load(*w, a)
                    }
                    Op::Store(w, a, v) => {
                        let (a, v) = (self.get(*a, &mut memo)?, self.get(*v, &mut memo)?);
                        mem.store(*w, a, v);
                        continue;
                    }
                    Op::Call(to, args) => {
                        let args = args
                            .iter()
                            .map(|&a| self.get(a, &mut memo))
                            .collect::<Result<Vec<_>, _>>()?;
                        let to = match to {
                            To::Fn(k) => *k,
                            To::Ptr(p) => self.get(*p, &mut memo)?,
                            To::Swi(n) => 0x1000_0000 | *n as u32,
                        };
                        let (x, y) = self.c.answer(t, mem, self.i, to, args, SP)?;
                        if let Some(&h) = his.get(&e) {
                            self.env.insert(h, y);
                        }
                        x
                    }
                    _ => continue,
                };
                self.env.insert(e, x);
            }
            let mut memo = HashMap::new();
            let to = match &bl.term {
                Term::Jump(t) => *t,
                Term::Br(c, x, y) => {
                    if self.get(*c, &mut memo)? != 0 {
                        *x
                    } else {
                        *y
                    }
                }
                Term::Switch(v, cases, d) => {
                    let v = self.get(*v, &mut memo)?;
                    match cases.iter().find(|c| c.0 == v).map(|c| c.1).or(*d) {
                        Some(t) => t,
                        None => return Err(Bad::Other("past a jump table")),
                    }
                }
                Term::Ret(v) => return v.iter().map(|&v| self.get(v, &mut memo)).collect(),
                Term::Stop => return Err(Bad::Other("stops")),
                Term::Leave(..) => return Err(Bad::Other("leaves")),
            };
            (from, b) = (b, to);
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Verdict {
    /// Runs compared, and those that couldn't be.
    pub runs: usize,
    pub skipped: usize,
    pub skips: BTreeMap<String, usize>,
    pub wrong: Option<String>,
    /// Blocks of the ARM code reached, of how many.
    pub cover: (usize, usize),
}

/// How two runs differ.
pub fn differ(w: &Game, r: &(Trace, End), c: &(Trace, End)) -> Option<String> {
    for (n, (x, y)) in r.0.events.iter().zip(&c.0.events).enumerate() {
        if x.to != y.to {
            return Some(format!("call {n} goes to {:#x}, not {:#x}", y.to, x.to));
        }
        for (k, (p, q)) in x.args.iter().zip(&y.args).enumerate() {
            let read = |s: &Sig| s.params.get(k).is_none_or(|p| p.read);
            if p != q && w.sigs.get(&x.to).is_none_or(read) {
                return Some(format!(
                    "call {n} ({:#x}) argument {k} is {q:#x}, not {p:#x}",
                    x.to
                ));
            }
        }
        if x.mem != y.mem {
            return Some(format!(
                "memory at call {n} ({:#x}): {}",
                x.to,
                memdiff(&x.mem, &y.mem)
            ));
        }
    }
    if r.0.events.len() != c.0.events.len() {
        return Some(format!(
            "{} calls, not {}",
            c.0.events.len(),
            r.0.events.len()
        ));
    }
    if r.1.ret != c.1.ret {
        return Some(format!("returns {:x?}, not {:x?}", c.1.ret, r.1.ret));
    }
    if r.1.mem != c.1.mem {
        return Some(format!(
            "memory at the end: {}",
            memdiff(&r.1.mem, &c.1.mem)
        ));
    }
    None
}

fn memdiff(a: &BTreeMap<u32, u8>, b: &BTreeMap<u32, u8>) -> String {
    let keys: BTreeSet<u32> = a.keys().chain(b.keys()).copied().collect();
    keys.into_iter()
        .filter(|k| a.get(k) != b.get(k))
        .take(3)
        .map(|k| format!("{k:#x} is {:x?}, not {:x?}", b.get(&k), a.get(&k)))
        .collect::<Vec<_>>()
        .join("; ")
}

pub type Side<'x> = &'x mut dyn FnMut(&Checker, &mut Mem, &Input) -> Result<(Trace, End), Bad>;

/// Compare `side` with the ARM code on `runs` inputs.
pub fn check(w: &Game, f: &Fun, base: &mut Mem, runs: usize, seed: u64, side: Side) -> Verdict {
    let mut c = Checker::new(w, f);
    let mut v = Verdict::default();
    let mut r = Rng(seed ^ f.key as u64);
    for n in 0..runs {
        // Every fourth run calls the real callees.
        let i = c.input(&mut r, base, n % 4 == 3);
        base.loads = (n < 40).then(Vec::new);
        let a = c.reference(base, &i);
        let loads = base.loads.take();
        base.reset();
        let b = side(&c, base, &i);
        base.reset();
        // What it loaded, for the runs after this one.
        if let Some(l) = loads {
            for (a, w) in l {
                let stack = (0x0300_6000..0x0300_7f00).contains(&a);
                if (0x0200_0000..0x0800_0000).contains(&a) && !stack && c.hot.len() < 200 {
                    c.hot.insert((a, w));
                }
            }
        }
        match (a, b) {
            (Ok(a), Ok(b)) => {
                v.runs += 1;
                if let Some(d) = differ(w, &a, &b) {
                    v.wrong = Some(format!(
                        "run {n} ({}): {d}",
                        if i.real {
                            "real callees"
                        } else {
                            "made-up callees"
                        }
                    ));
                    return v;
                }
            }
            (Ok(_), Err(e)) => {
                if matches!(e, Bad::Other("divides by zero" | "a misaligned access")) {
                    v.skipped += 1;
                } else {
                    v.wrong = Some(format!("run {n}: {e:?} where the code returns"));
                    return v;
                }
            }
            (Err(e), _) => {
                *v.skips.entry(format!("{e:?}")).or_default() += 1;
                v.skipped += 1;
            }
        }
    }
    v
}

/// Which level to check.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Values,
    Tree,
}

/// What came of checking a function.
#[derive(Clone, Debug)]
pub enum Said {
    /// It did what the ARM code did, in every run that could be compared.
    Agrees(Verdict),
    Differs(String),
    /// No run could be compared, and why not.
    NoRun(String),
    NotConverted(String),
}

/// Checks functions beside the interpreter, `runs` inputs each, from the
/// memory in `base`.
pub fn all(g: &Game, ks: &[u32], level: Level, runs: usize, base: &Mem) -> Vec<(u32, Said)> {
    let base = std::sync::Mutex::new(base.clone());
    let one = |m: &mut Mem, k: u32| -> Result<Verdict, String> {
        let l = match level {
            Level::Values => (crate::lift::values(g, k)?, None),
            Level::Tree => {
                let l = crate::lift::lift(g, k)?;
                (l.values, Some(l.tree))
            }
        };
        Ok(check(g, &l.0, m, runs, 1, &mut |c, m, i| match &l.1 {
            None => c.values(m, i),
            Some(p) => c.tree(m, i, p),
        }))
    };
    ks.par_iter()
        .map_init(
            || base.lock().unwrap().clone(),
            |m, &k| {
                let said = match one(m, k) {
                    Err(e) => Said::NotConverted(e),
                    Ok(Verdict { wrong: Some(d), .. }) => Said::Differs(d),
                    Ok(v) if v.runs == 0 => {
                        let why = v.skips.iter().max_by_key(|s| s.1);
                        Said::NoRun(why.map_or(String::new(), |w| w.0.clone()))
                    }
                    Ok(v) => Said::Agrees(v),
                };
                (k, said)
            },
        )
        .collect()
}
