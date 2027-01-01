//! Runs a program tree as the Rust it prints would run: an operation's
//! width and sign are its type's, arguments run left to right, `&&` and
//! `if` only what they reach.

use crate::check::{BIOS, Bad, Checker, JUNK, Ran, SP, Trace};
use crate::inputs::Input;
use crate::mem::Mem;
use crate::tree::{Callee, K, Place, Prog, Root, S, Step, T, X};
use crate::value::{Bin, Rel, W};
use codegen::types::Ty;

pub enum Flow {
    On,
    Break(usize),
    Again(usize),
    Ret(Option<u32>),
}

pub struct Run<'a, 'b> {
    pub c: &'a Checker<'b>,
    pub p: &'a Prog,
    pub i: &'a Input,
    pub vars: Vec<u32>,
    pub steps: usize,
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
    pub fn tree(&self, mem: &mut Mem, i: &Input, p: &Prog) -> Result<Ran, Bad> {
        let mut t = self.enter(mem, i);
        let ret = self.ret(mem, i, p, &mut t);
        self.ended(mem, i, t, ret.map(|x| x.into_iter().collect()))
    }

    fn ret(&self, mem: &mut Mem, i: &Input, p: &Prog, t: &mut Trace) -> Result<Option<u32>, Bad> {
        // An unset variable is junk, not 0.
        let mut vars = vec![JUNK; p.vars.len()];
        for (n, l) in p.vars.iter().enumerate() {
            if let Some(k) = l.param {
                vars[n] = l.t.wrap(i.params.get(k).copied().unwrap_or(0));
            }
        }
        let mut r = Run {
            c: self,
            p,
            i,
            vars,
            steps: 0,
        };
        match r.list(&p.body, mem, t)? {
            Flow::Ret(None) | Flow::On if p.ret.is_some() => Err(Bad::Other("ends with no result")),
            Flow::Ret(x) => Ok(x),
            Flow::On => Ok(None),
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
        if self.steps > 200_000 {
            return Err(Bad::Steps);
        }
        match s {
            S::Let(v, x) | S::Set(v, x) => {
                let x = self.x(x, mem, t)?;
                self.vars[*v] = self.p.vars[*v].t.wrap(x);
            }
            S::Decl(v) => self.vars[*v] = 0xbad0_bad2,
            S::Store(p, x) => {
                let v = self.x(x, mem, t)?;
                let (a, w) = self.place(p, mem, t)?;
                match &p.bits {
                    Some((_, lo, n)) => {
                        let m = crate::simp::mask(*n) << lo;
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
                if self.steps > 200_000 {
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
                if self.steps > 200_000 {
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
                let ty = self.p.vars[*v].t.clone();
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
                    if self.steps > 200_000 {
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

    fn place(&mut self, p: &Place, mem: &mut Mem, t: &mut Trace) -> Result<(u32, W), Bad> {
        let a = self.address(p, mem, t)?;
        let w = width(&p.ty);
        if p.bits.is_none() && a % w.bytes() != 0 {
            return Err(Bad::Misaligned(a));
        }
        Ok((a, w))
    }

    fn address(&mut self, p: &Place, mem: &mut Mem, t: &mut Trace) -> Result<u32, Bad> {
        let mut a = match &p.root {
            Root::Global(a) => *a,
            Root::Ptr(x) | Root::Raw(x) => self.x(x, mem, t)?,
            Root::Local(i) => SP.wrapping_add(self.p.objs[*i].1 as u32),
        };
        for s in &p.steps {
            a = a.wrapping_add(match s {
                Step::Field(_, o) => *o,
                Step::Off(o) => *o as u32,
                Step::Idx(x, n) | Step::At(x, n) => self.x(x, mem, t)?.wrapping_mul(*n),
            });
        }
        Ok(a)
    }

    fn x(&mut self, x: &X, mem: &mut Mem, t: &mut Trace) -> Result<u32, Bad> {
        let r = match &x.k {
            K::Int(c) | K::Func(c) => *c,
            K::Var(v) => self.vars[*v],
            K::Unset => JUNK,
            K::Read(p) => {
                let (a, w) = self.place(p, mem, t)?;
                let v = mem.load(w, a);
                match &p.bits {
                    Some((_, lo, n)) => {
                        let v = v >> lo & crate::simp::mask(*n);
                        if x.t.signed() && v >> (n - 1) & 1 != 0 {
                            v | !crate::simp::mask(*n)
                        } else {
                            v
                        }
                    }
                    None => x.t.wrap(v),
                }
            }
            K::Addr(p) => self.address(p, mem, t)?,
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
                crate::simp::eval_bin(o, p, q).ok_or(Bad::Other("divides by zero"))?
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
            K::Call(c, args) => {
                let to = match c {
                    Callee::Fn(k) => *k,
                    Callee::Ptr(x) => self.x(x, mem, t)?,
                    Callee::Bios(n) => BIOS | *n as u32,
                    Callee::Wait(w, at) => w.id(*at),
                };
                let mut v = vec![];
                for a in args {
                    v.push(self.x(a, mem, t)?);
                }
                self.c.answer(t, mem, self.i, to, v)?.0
            }
        };
        Ok(x.t.wrap(r))
    }
}

fn less(t: &T, a: u32, b: u32) -> bool {
    if t.signed() {
        (a as i32) < b as i32
    } else {
        a < b
    }
}
