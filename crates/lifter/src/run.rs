//! Runs a program tree as the Rust it prints would run: an operation's
//! width and sign are its type's, arguments run left to right, `&&` and
//! `if` only what they reach.

use crate::check::{BIOS, Bad, Checker, JUNK, Ran, Trace};
use crate::inputs::Input;
use crate::mem::{Mem, REGIONS, real};
use crate::prog::{Callee, K, Place, Root, S, Step, X};
use crate::value::{Bin, Rel, W, pointed};
use crate::view::Tree;
use crate::word::T;
use codegen::types::Ty;

/// How many statements and rounds of loops a run may be.
pub const STEPS: usize = 200_000;

pub enum Flow {
    On,
    Break(usize),
    Again(usize),
    Ret(Option<u32>),
}

pub struct Run<'a, 'b> {
    pub c: &'a Checker<'b>,
    pub p: &'a Tree,
    pub i: &'a Input,
    pub vars: Vec<u32>,
    pub steps: usize,
    /// Words made at once: what a value of such a type is counts them.
    pub many: Vec<Vec<u32>>,
}

fn width(t: &Ty) -> W {
    match t {
        Ty::U8 | Ty::I8 => W::B,
        Ty::U16 | Ty::I16 => W::H,
        _ => W::W,
    }
}

impl Checker<'_> {
    /// The program level.
    pub fn tree(&self, mem: &mut Mem, i: &Input) -> Result<Ran, Bad> {
        let p = self.v.tree.as_ref().ok_or(Bad::Other("no tree"))?;
        let mut t = self.enter(mem, i);
        let ret = self.ret(mem, i, p, &mut t);
        self.ended(mem, i, t, ret)
    }

    fn ret(&self, mem: &mut Mem, i: &Input, p: &Tree, t: &mut Trace) -> Result<Vec<u32>, Bad> {
        // An unset variable is junk, not 0.
        let mut vars = vec![JUNK; p.vars.len()];
        for (n, l) in p.vars.iter().enumerate() {
            if let Some(k) = l.1 {
                vars[n] = l.0.wrap(i.params.get(k).copied().unwrap_or(0));
            }
        }
        let mut r = Run {
            c: self,
            p,
            i,
            vars,
            steps: 0,
            many: vec![],
        };
        let n = self.f.sig.gives.len();
        match r.list(&p.body, mem, t)? {
            Flow::Ret(None) | Flow::On if p.ret => Err(Bad::Other("ends with no result")),
            Flow::Ret(Some(x)) if n > 1 => Ok(r.many[x as usize].clone()),
            Flow::Ret(x) => Ok(x.into_iter().collect()),
            Flow::On => Ok(vec![]),
            _ => Err(Bad::Other("a jump to no label")),
        }
    }
}

impl Run<'_, '_> {
    fn list(&mut self, s: &[S], mem: &mut Mem, t: &mut Trace) -> Result<Flow, Bad> {
        for s in s {
            match self.one(s, mem, t)? {
                Flow::On => {}
                f => return Ok(f),
            }
        }
        Ok(Flow::On)
    }

    fn one(&mut self, s: &S, mem: &mut Mem, t: &mut Trace) -> Result<Flow, Bad> {
        self.steps += 1;
        mem.work += 1;
        if self.steps > STEPS {
            return Err(Bad::Steps);
        }
        match s {
            S::Let(v, x) | S::Set(v, x) => {
                let x = self.x(x, mem, t)?;
                self.vars[*v] = self.p.vars[*v].0.wrap(x);
            }
            S::Decl(v) => self.vars[*v] = 0xbad0_bad2,
            S::Store(p, x) => {
                let v = self.x(x, mem, t)?;
                let (a, w) = self.place(p, mem, t)?;
                match &p.bits {
                    Some((_, lo, n)) => {
                        let m = crate::word::mask(*n) << lo;
                        let old = mem.load(w, a);
                        mem.store(w, a, old & !m | v << lo & m);
                    }
                    None => mem.store(w, a, v),
                }
            }
            S::Do(x) => {
                self.x(x, mem, t)?;
            }
            S::If(c, a, b) => {
                let c = self.x(c, mem, t)?;
                return self.list(if c != 0 { a } else { b }, mem, t);
            }
            S::Loop(l, a) => loop {
                self.steps += 1;
                if self.steps > STEPS {
                    return Err(Bad::Steps);
                }
                match self.list(a, mem, t)? {
                    Flow::Break(x) if x == *l => break,
                    Flow::Again(x) if x == *l => {}
                    Flow::On => {}
                    f => return Ok(f),
                }
            },
            S::While(l, c, a) => loop {
                self.steps += 1;
                if self.steps > STEPS {
                    return Err(Bad::Steps);
                }
                if self.x(c, mem, t)? == 0 {
                    break;
                }
                match self.list(a, mem, t)? {
                    Flow::Break(x) if x == *l => break,
                    Flow::Again(x) if x == *l => {}
                    Flow::On => {}
                    f => return Ok(f),
                }
            },
            S::For(l, v, a, b, s) => {
                let ty = self.p.vars[*v].0.clone();
                let mut i = self.x(a, mem, t)?;
                let end = self.x(b, mem, t)?;
                while less(&ty, i, end) {
                    self.vars[*v] = i;
                    match self.list(s, mem, t)? {
                        Flow::Break(x) if x == *l => break,
                        Flow::Again(x) if x == *l => {}
                        Flow::On => {}
                        f => return Ok(f),
                    }
                    i = ty.wrap(i.wrapping_add(1));
                    self.steps += 1;
                    if self.steps > STEPS {
                        return Err(Bad::Steps);
                    }
                }
                // Out of scope after the loop.
                self.vars[*v] = 0xbad0_bad1;
            }
            S::Match(x, c, d) => {
                let v = self.x(x, mem, t)?;
                let arm = c.iter().find(|c| c.0.contains(&v)).map_or(d, |c| &c.1);
                return self.list(arm, mem, t);
            }
            S::Block(l, a) => match self.list(a, mem, t)? {
                Flow::Break(x) if x == *l => {}
                f => return Ok(f),
            },
            S::Break(l) => return Ok(Flow::Break(*l)),
            S::Continue(l) => return Ok(Flow::Again(*l)),
            S::Return(x) => {
                let v = match x {
                    Some(x) => Some(self.x(x, mem, t)?),
                    None => None,
                };
                return Ok(Flow::Ret(v));
            }
            S::Stop => return Err(Bad::Stopped),
        }
        Ok(Flow::On)
    }

    fn words(&mut self, all: Vec<u32>) -> u32 {
        self.many.push(all);
        self.many.len() as u32 - 1
    }

    fn place(&mut self, p: &Place, mem: &mut Mem, t: &mut Trace) -> Result<(u32, W), Bad> {
        let w = width(&p.ty);
        let (a, from, (lo, hi)) = self.address(p, mem, t)?;
        let own = matches!(p.root, Root::Local(i) if !self.p.lent.contains(&i));
        // Its size, and whether the print has a reference there.
        let crate::view::Placed { size, referred, .. } = *self.c.places[&address(p)];
        let all = room(from, mem.rom.len() as u32).filter(|_| !own);
        let (o, all) = all.unwrap_or((0, size));
        let (lo, hi) = (o as i64 + lo, o as i64 + hi.max(lo + w.bytes() as i64));
        let out = lo < 0 || hi > all as i64;
        mem.astray |= out;
        if own && out {
            return Err(Bad::Past(a));
        }
        // Only what is printed as the CPU's load or store can be off.
        if p.bits.is_none() && a % w.bytes() != 0 && referred {
            return Err(Bad::Misaligned(a));
        }
        Ok((a, w))
    }

    /// Where a place is, where the thing it is in is, and from where to where
    /// in that the elements are that the print goes through to it. It has
    /// more bits for that than an address.
    fn address(
        &mut self,
        p: &Place,
        mem: &mut Mem,
        t: &mut Trace,
    ) -> Result<(u32, u32, (i64, i64)), Bad> {
        let mut a = match &p.root {
            Root::Global(a) => *a,
            Root::Ptr(x) | Root::Raw(x) => self.x(x, mem, t)?,
            Root::Local(i) => self.c.sp().wrapping_add(self.p.objs[*i] as u32),
        };
        let (mut from, mut off, mut all) = (a, 0, (0, 0));
        let arrays = &self
            .c
            .places
            .get(&address(p))
            .map_or(&[][..], |p| &p.arrays);
        for (k, s) in p.steps.iter().enumerate() {
            let by = match s {
                Step::Field(_, o) => *o as i64,
                Step::Off(o) => *o as i64,
                Step::Idx(x, n) | Step::At(x, n) => {
                    let x = self.x(x, mem, t)?;
                    // Into the next row of a table that is its own.
                    if arrays.get(k).is_some_and(|has| has.is_some_and(|n| x >= n)) {
                        return Err(Bad::Past(a.wrapping_add(x.wrapping_mul(*n))));
                    }
                    x as i32 as i64 * *n as i64
                }
            };
            a = a.wrapping_add(by as u32);
            off += by;
            match s {
                Step::Idx(_, n) => all = (all.0.min(off), all.1.max(off + *n as i64)),
                Step::At(..) | Step::Off(_) => (from, off, all) = (a, 0, (0, 0)),
                Step::Field(..) => {}
            }
        }
        Ok((a, from, (all.0.min(off), all.1.max(off))))
    }

    fn x(&mut self, x: &X, mem: &mut Mem, t: &mut Trace) -> Result<u32, Bad> {
        let r = match &x.k {
            K::Int(c) | K::Func(c) => *c,
            K::Var(v) => self.vars[*v],
            K::Unset => JUNK,
            K::Read(p) => {
                let (a, w) = self.place(p, mem, t)?;
                let v = mem.register(w, a, p.bits.is_none() && x.t == T::I16);
                match &p.bits {
                    Some((_, lo, n)) => {
                        let v = v >> lo & crate::word::mask(*n);
                        if x.t.signed() && v >> (n - 1) & 1 != 0 {
                            v | !crate::word::mask(*n)
                        } else {
                            v
                        }
                    }
                    None => x.t.wrap(v),
                }
            }
            K::Addr(p) => {
                let (a, _, (lo, hi)) = self.address(p, mem, t)?;
                // The print works it out in the middle of as much as twice the
                // RAM.
                let most = REGIONS[1].1 as i64;
                mem.astray |= lo < -most || hi > most;
                a
            }
            K::Not(a) => !self.x(a, mem, t)?,
            K::Neg(a) => self.x(a, mem, t)?.wrapping_neg(),
            K::LNot(a) => (self.x(a, mem, t)? == 0) as u32,
            K::Cast(a) => {
                let v = self.x(a, mem, t)?;
                match &x.t {
                    T::Bool => return Err(Bad::Other("a cast to bool")),
                    t => t.wrap(v),
                }
            }
            K::Bin(o, a, b) => {
                let (p, q) = (self.x(a, mem, t)?, self.x(b, mem, t)?);
                // `/`, `%` and `>>` go by their operand's sign.
                let o = match (o, a.t.signed()) {
                    (Bin::SDiv | Bin::UDiv, s) => {
                        if s {
                            Bin::SDiv
                        } else {
                            Bin::UDiv
                        }
                    }
                    (Bin::SRem | Bin::URem, s) => {
                        if s {
                            Bin::SRem
                        } else {
                            Bin::URem
                        }
                    }
                    (Bin::Shr | Bin::Sar, s) => {
                        if s {
                            Bin::Sar
                        } else {
                            Bin::Shr
                        }
                    }
                    (o, _) => *o,
                };
                crate::word::eval_bin(o, p, q).ok_or(Bad::Other("divides by zero"))?
            }
            K::Rel(r, a, b) => {
                let (p, q) = (self.x(a, mem, t)?, self.x(b, mem, t)?);
                (match r {
                    Rel::Eq => p == q,
                    Rel::Ne => p != q,
                    Rel::Ult | Rel::Slt => less(&a.t, p, q),
                    Rel::Ule | Rel::Sle => !less(&a.t, q, p),
                }) as u32
            }
            K::And(a, b) => (self.x(a, mem, t)? != 0 && self.x(b, mem, t)? != 0) as u32,
            K::Or(a, b) => (self.x(a, mem, t)? != 0 || self.x(b, mem, t)? != 0) as u32,
            K::If(c, a, b) => {
                if self.x(c, mem, t)? != 0 {
                    self.x(a, mem, t)?
                } else {
                    self.x(b, mem, t)?
                }
            }
            K::Call(c, args, _) => {
                let to = match c {
                    Callee::Fn(k) => *k,
                    Callee::Ptr(x) => pointed(self.x(x, mem, t)?),
                    Callee::Bios(n) => BIOS | *n as u32,
                    Callee::Wait(w, at) => w.id(*at),
                    Callee::Cpu(c) => c.id(),
                };
                let mut v = vec![];
                for a in args {
                    v.push(self.x(a, mem, t)?);
                }
                let all = self.c.answer(t, mem, self.i, to, v)?;
                match x.t {
                    T::Words(_) => self.words(all),
                    _ => all.first().copied().unwrap_or(JUNK),
                }
            }
            K::Many(all) => {
                let all = all.iter().map(|x| self.x(x, mem, t));
                let all = all.collect::<Result<Vec<u32>, Bad>>()?;
                self.words(all)
            }
            K::Nth(x, n) => {
                let all = self.x(x, mem, t)? as usize;
                let all = self.many.get(all).ok_or(Bad::Other("words nothing made"))?;
                all.get(*n).copied().unwrap_or(JUNK)
            }
        };
        Ok(x.t.wrap(r))
    }
}

/// What a place of a tree that stays where it is is known by.
pub fn address(p: &Place) -> usize {
    std::ptr::from_ref(p).addr()
}

pub fn less(t: &T, a: u32, b: u32) -> bool {
    if t.signed() {
        (a as i32) < b as i32
    } else {
        a < b
    }
}

/// Where in its memory `a` is, and how big that is: what goes on from it
/// stays in it. RAM and the cartridge, which the program has as a whole.
fn room(a: u32, rom: u32) -> Option<(u32, u32)> {
    let (start, size) = match a >> 24 {
        2 | 3 => REGIONS[(a >> 24) as usize - 1],
        8 | 9 => (0x0800_0000, rom),
        _ => return None,
    };
    let o = real(a) - start;
    (o < size).then_some((o, size))
}
