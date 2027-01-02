//! Two loop-free forms of one function, as a question for an SMT solver:
//! is there an input for which their calls (what is called, with which
//! arguments and memory), results or memory at the end differ?
//!
//! What a callee answers and does to memory is anything, but the same for
//! both. Assumed: pointers don't point into this function's frame, loads and
//! stores are aligned, callees' results have the bits already found.

use crate::game::Game;
use crate::simp::mask;
use crate::value::{Bin, Fun, Op, Rel, Term, To, V, W};
use std::collections::{BTreeSet, HashMap};
use std::fmt::Write;

#[derive(Clone, Debug, PartialEq)]
enum X {
    C(u32),
    /// The entry stack pointer and this.
    Sp(i32),
    E(String),
}

#[derive(Clone)]
struct Path {
    guard: Vec<String>,
    mem: String,
    /// Bytes of the frame: a value and which of its bytes.
    frame: HashMap<i32, (X, u32)>,
    env: HashMap<V, X>,
    /// Target, arguments, memory.
    calls: Vec<(X, Vec<X>, String)>,
    ret: Vec<X>,
    /// Pairs that must be equal for the caller to go on.
    leaves: Vec<(X, X)>,
}

struct Side<'a> {
    w: &'a Game,
    f: &'a Fun,
    s: &'a mut String,
    free: &'a mut BTreeSet<String>,
    n: &'a mut usize,
    out: Vec<Path>,
    /// Jump tables, whose words the solver is told.
    tables: BTreeSet<u32>,
}

fn text(x: &X) -> Result<String, String> {
    match x {
        X::C(c) => Ok(format!("#x{c:08x}")),
        X::E(e) => Ok(e.clone()),
        X::Sp(_) => Err("a stack address goes somewhere".into()),
    }
}

impl Side<'_> {
    fn name(&mut self, sort: &str, e: String) -> String {
        *self.n += 1;
        let n = format!("e{}", self.n);
        let _ = writeln!(self.s, "(define-fun {n} () {sort} {e})");
        n
    }
    fn bv(&mut self, e: String) -> X {
        X::E(self.name("(_ BitVec 32)", e))
    }
    fn var(&mut self, n: String) -> X {
        self.free.insert(n.clone());
        X::E(n)
    }
    fn truth(&mut self, e: String) -> X {
        self.bv(format!("(ite {e} #x00000001 #x00000000)"))
    }

    fn bin(&mut self, o: Bin, a: X, b: X) -> Result<X, String> {
        if let (X::C(a), X::C(b)) = (&a, &b)
            && let Some(c) = crate::simp::eval_bin(o, *a, *b)
        {
            return Ok(X::C(c));
        }
        match (o, &a, &b) {
            (Bin::Add, X::Sp(s), X::C(c)) | (Bin::Add, X::C(c), X::Sp(s)) => {
                return Ok(X::Sp(s.wrapping_add(*c as i32)));
            }
            (Bin::Sub, X::Sp(s), X::C(c)) => return Ok(X::Sp(s.wrapping_sub(*c as i32))),
            _ => {}
        }
        let (a, bt) = (text(&a)?, text(&b)?);
        let amt = format!("(bvand {bt} #x000000ff)");
        let e = match o {
            Bin::Add => format!("(bvadd {a} {bt})"),
            Bin::Sub => format!("(bvsub {a} {bt})"),
            Bin::Mul => format!("(bvmul {a} {bt})"),
            Bin::And => format!("(bvand {a} {bt})"),
            Bin::Or => format!("(bvor {a} {bt})"),
            Bin::Xor => format!("(bvxor {a} {bt})"),
            Bin::Shl => format!("(bvshl {a} {amt})"),
            Bin::Shr => format!("(bvlshr {a} {amt})"),
            Bin::Sar => format!("(bvashr {a} {amt})"),
            Bin::Ror => format!(
                "(bvor (bvlshr {a} (bvand {bt} #x0000001f)) (bvshl {a} (bvand (bvneg {bt}) #x0000001f)))"
            ),
            Bin::SDiv => format!("(bvsdiv {a} {bt})"),
            Bin::UDiv => format!("(bvudiv {a} {bt})"),
            Bin::SRem => format!("(bvsrem {a} {bt})"),
            Bin::URem => format!("(bvurem {a} {bt})"),
            Bin::MulHiU | Bin::MulHiS => {
                let x = if o == Bin::MulHiU {
                    "zero_extend"
                } else {
                    "sign_extend"
                };
                format!("((_ extract 63 32) (bvmul ((_ {x} 32) {a}) ((_ {x} 32) {bt})))")
            }
        };
        Ok(self.bv(e))
    }

    fn get(&mut self, v: V, p: &mut Path) -> Result<X, String> {
        if let Some(x) = p.env.get(&v) {
            return Ok(x.clone());
        }
        let x = match self.f.ops[v].clone() {
            Op::Const(c) => X::C(c),
            Op::Param(n) => self.var(format!("p{n}")),
            Op::Entry(n) => self.var(format!("entry{n}")),
            Op::Sp(o) => X::Sp(o),
            // The rules take it as 0 where they look at bits.
            Op::Undef(_) => X::C(0),
            Op::Copy(a) => self.get(a, p)?,
            Op::Not(a) => {
                let a = self.get(a, p)?;
                self.bin(Bin::Xor, a, X::C(!0))?
            }
            Op::Neg(a) => {
                let a = self.get(a, p)?;
                self.bin(Bin::Sub, X::C(0), a)?
            }
            Op::LNot(a) => {
                let a = text(&self.get(a, p)?)?;
                self.truth(format!("(= {a} #x00000000)"))
            }
            Op::Bin(o, a, b) => {
                let (a, b) = (self.get(a, p)?, self.get(b, p)?);
                if matches!(o, Bin::SDiv | Bin::UDiv | Bin::SRem | Bin::URem) {
                    p.guard.push(format!("(not (= {} #x00000000))", text(&b)?));
                }
                self.bin(o, a, b)?
            }
            Op::Rel(o, a, b) => {
                let (a, b) = (text(&self.get(a, p)?)?, text(&self.get(b, p)?)?);
                self.truth(match o {
                    Rel::Eq => format!("(= {a} {b})"),
                    Rel::Ne => format!("(not (= {a} {b}))"),
                    Rel::Ult => format!("(bvult {a} {b})"),
                    Rel::Ule => format!("(bvule {a} {b})"),
                    Rel::Slt => format!("(bvslt {a} {b})"),
                    Rel::Sle => format!("(bvsle {a} {b})"),
                })
            }
            Op::Sel(c, a, b) => {
                let c = text(&self.get(c, p)?)?;
                let (a, b) = (text(&self.get(a, p)?)?, text(&self.get(b, p)?)?);
                self.bv(format!("(ite (= {c} #x00000000) {b} {a})"))
            }
            Op::Bits { v, lo, n, signed } => {
                let a = self.get(v, p)?;
                if let X::C(c) = a {
                    let x = c >> lo & mask(n);
                    X::C(if signed && x >> (n - 1) & 1 != 0 {
                        x | !mask(n)
                    } else {
                        x
                    })
                } else if n == 32 {
                    a
                } else {
                    let a = text(&a)?;
                    self.bv(format!(
                        "((_ {} {}) ((_ extract {} {lo}) {a}))",
                        if signed { "sign_extend" } else { "zero_extend" },
                        32 - n,
                        lo + n - 1
                    ))
                }
            }
            Op::Carry(a, b, c) | Op::Over(a, b, c) => {
                let over = matches!(self.f.ops[v], Op::Over(..));
                let (a, b, c) = (
                    text(&self.get(a, p)?)?,
                    text(&self.get(b, p)?)?,
                    text(&self.get(c, p)?)?,
                );
                let e = if over { "sign_extend" } else { "zero_extend" };
                let sum = self.name(
                    "(_ BitVec 33)",
                    format!("(bvadd ((_ {e} 1) {a}) ((_ {e} 1) {b}) ((_ zero_extend 32) (ite (= {c} #x00000000) #b0 #b1)))"),
                );
                if over {
                    self.truth(format!(
                        "(not (= ((_ extract 32 32) {sum}) ((_ extract 31 31) {sum})))"
                    ))
                } else {
                    self.truth(format!("(= ((_ extract 32 32) {sum}) #b1)"))
                }
            }
            Op::ShCarry { kind, v, amt, .. } => {
                let (x, X::C(c @ 1..32)) = (self.get(v, p)?, self.get(amt, p)?) else {
                    return Err("the carry of a shift by a register".into());
                };
                let x = text(&x)?;
                let bit = if kind == 0 { 32 - c } else { c - 1 };
                self.bv(format!(
                    "((_ zero_extend 31) ((_ extract {bit} {bit}) {x}))"
                ))
            }
            Op::Load(..) | Op::Store(..) | Op::Call(..) | Op::Phi(_) | Op::Nth(..) => {
                return Err("read before it is made".into());
            }
        };
        p.env.insert(v, x.clone());
        Ok(x)
    }

    fn load(&mut self, p: &mut Path, w: W, a: X) -> Result<X, String> {
        let n = w.bytes();
        match a {
            X::Sp(o) => {
                let bytes: Vec<(X, u32)> = (0..n as i32)
                    .map(|i| {
                        let at = o + i;
                        if let Some(b) = p.frame.get(&at) {
                            b.clone()
                        } else if at >= 0 {
                            (self.var(format!("p{}", 4 + at / 4)), at as u32 % 4)
                        } else {
                            (X::C(0), 0)
                        }
                    })
                    .collect();
                if bytes
                    .iter()
                    .enumerate()
                    .all(|(i, b)| b.0 == bytes[0].0 && b.1 == i as u32)
                {
                    return if n == 4 {
                        Ok(bytes[0].0.clone())
                    } else {
                        self.bin(Bin::And, bytes[0].0.clone(), X::C(w.mask()))
                    };
                }
                let mut e = X::C(0);
                for (i, (x, k)) in bytes.into_iter().enumerate() {
                    let b = self.bin(Bin::Shr, x, X::C(8 * k))?;
                    let b = self.bin(Bin::And, b, X::C(0xff))?;
                    let b = self.bin(Bin::Shl, b, X::C(8 * i as u32))?;
                    e = self.bin(Bin::Or, e, b)?;
                }
                Ok(e)
            }
            X::C(c) if c >> 25 == 4 && (c - 0x0800_0000) as usize + 4 <= self.w.rom.len() => {
                let o = (c - 0x0800_0000) as usize;
                Ok(X::C(
                    (0..n as usize)
                        .map(|i| (self.w.rom[o + i] as u32) << (8 * i))
                        .sum(),
                ))
            }
            a => {
                let a = text(&a)?;
                self.aligned(p, w, &a);
                let m = p.mem.clone();
                let bytes: Vec<String> = (0..n)
                    .rev()
                    .map(|i| format!("(select {m} (bvadd {a} #x{i:08x}))"))
                    .collect();
                Ok(self.bv(match w {
                    W::B => format!("((_ zero_extend 24) {})", bytes[0]),
                    W::H => format!("((_ zero_extend 16) (concat {}))", bytes.join(" ")),
                    W::W => format!("(concat {})", bytes.join(" ")),
                }))
            }
        }
    }
    fn aligned(&mut self, p: &mut Path, w: W, a: &str) {
        if w != W::B {
            p.guard.push(format!(
                "(= (bvand {a} #x{:08x}) #x00000000)",
                w.bytes() - 1
            ));
        }
    }

    fn walk(&mut self, mut p: Path, mut b: usize, mut from: usize) -> Result<(), String> {
        loop {
            let bl = self.f.blocks[b].clone();
            let mut next = vec![];
            for &q in &bl.phis {
                let Op::Phi(a) = &self.f.ops[q] else { continue };
                let v = a
                    .iter()
                    .find(|x| x.0 == from)
                    .ok_or("a phi with no way in")?
                    .1;
                next.push((q, self.get(v, &mut p)?));
            }
            p.env.extend(next);
            for &e in &bl.effs {
                match self.f.ops[e].clone() {
                    Op::Load(w, a) => {
                        let a = self.get(a, &mut p)?;
                        let x = self.load(&mut p, w, a)?;
                        p.env.insert(e, x);
                    }
                    Op::Store(w, a, x) => {
                        let (a, x) = (self.get(a, &mut p)?, self.get(x, &mut p)?);
                        if let X::Sp(o) = a {
                            for i in 0..w.bytes() {
                                p.frame.insert(o + i as i32, (x.clone(), i));
                            }
                            continue;
                        }
                        let (a, x) = (text(&a)?, text(&x)?);
                        self.aligned(&mut p, w, &a);
                        let mut m = p.mem.clone();
                        for i in 0..w.bytes() {
                            m = format!(
                                "(store {m} (bvadd {a} #x{i:08x}) ((_ extract {} {}) {x}))",
                                8 * i + 7,
                                8 * i
                            );
                        }
                        p.mem = self.name("(Array (_ BitVec 32) (_ BitVec 8))", m);
                    }
                    Op::Call(to, args) => {
                        let mut a = vec![];
                        for v in args {
                            a.push(self.get(v, &mut p)?);
                        }
                        if let To::Fn(k) = to
                            && let Some(o) = self.w.division(k)
                        {
                            p.guard
                                .push(format!("(not (= {} #x00000000))", text(&a[1])?));
                            let x = self.bin(o, a[0].clone(), a[1].clone())?;
                            p.env.insert(e, x);
                            continue;
                        }
                        let t = match to {
                            To::Fn(k) => X::C(k),
                            To::Ptr(v) => self.get(v, &mut p)?,
                            To::Swi(n) => X::C(0x1000_0000 | n as u32),
                            To::Wait(w, at) => X::C(w.id(at)),
                            To::Cpu(c) => X::C(c.id()),
                        };
                        for x in a.iter().chain([&t]) {
                            text(x)?;
                        }
                        let n = p.calls.len();
                        let r = self.var(format!("r{n}"));
                        if let To::Fn(k) = to
                            && let Some(b) = self.w.bits.get(&k)
                        {
                            p.guard
                                .push(format!("(= (bvand r{n} #x{:08x}) #x00000000)", !b));
                        }
                        p.env.insert(e, r);
                        for (v, o) in self.f.ops.iter().enumerate() {
                            if let Op::Nth(c, i) = *o
                                && c == e
                            {
                                let name = match i {
                                    0 => format!("r{n}"),
                                    i => format!("r{n}_{i}"),
                                };
                                let r = self.var(name);
                                p.env.insert(v, r);
                            }
                        }
                        p.calls
                            .push((t, a, std::mem::replace(&mut p.mem, format!("m{n}"))));
                    }
                    _ => {}
                }
            }
            let (to, rest): (usize, Vec<(String, usize)>) = match bl.term {
                Term::Jump(t) => (t, vec![]),
                Term::Br(c, x, y) => match self.get(c, &mut p)? {
                    X::C(c) => (if c != 0 { x } else { y }, vec![]),
                    c => {
                        let c = text(&c)?;
                        let mut q = p.clone();
                        q.guard.push(format!("(= {c} #x00000000)"));
                        self.fork(q, y, b)?;
                        p.guard.push(format!("(not (= {c} #x00000000))"));
                        (x, vec![])
                    }
                },
                Term::Switch(v, cases, d) => {
                    {
                        let mut work = vec![v];
                        while let Some(x) = work.pop() {
                            if let Ok(X::C(c)) = self.get(x, &mut p)
                                && c >> 25 == 4
                            {
                                self.tables.insert(c);
                            } else if !matches!(self.f.ops[x], Op::Phi(_) | Op::Call(..)) {
                                work.extend(self.f.ops[x].uses());
                            }
                        }
                    }
                    let v = text(&self.get(v, &mut p)?)?;
                    for (k, t) in &cases {
                        let mut q = p.clone();
                        q.guard.push(format!("(= {v} #x{k:08x})"));
                        self.fork(q, *t, b)?;
                    }
                    let Some(d) = d else { return Ok(()) };
                    p.guard
                        .extend(cases.iter().map(|c| format!("(not (= {v} #x{:08x}))", c.0)));
                    (d, vec![])
                }
                Term::Ret(v) => {
                    for x in v {
                        let x = self.get(x, &mut p)?;
                        p.ret.push(x);
                    }
                    self.out.push(p);
                    return Ok(());
                }
                Term::Leave(to, regs, _) => {
                    let mut want = vec![(self.get(to, &mut p)?, self.var("entry14".into()))];
                    let (gives, keeps) = regs.split_at(self.f.sig.gives.len());
                    for (&v, r) in keeps.iter().zip(crate::build::KEEPS) {
                        let came = match r {
                            13 => X::Sp(0),
                            r => self.var(format!("entry{r}")),
                        };
                        want.push((self.get(v, &mut p)?, came));
                    }
                    p.leaves = want;
                    for &x in gives {
                        let x = self.get(x, &mut p)?;
                        p.ret.push(x);
                    }
                    self.out.push(p);
                    return Ok(());
                }
                Term::Stop => return Err("stops".into()),
            };
            let _ = rest;
            (from, b) = (b, to);
        }
    }
    fn fork(&mut self, p: Path, b: usize, from: usize) -> Result<(), String> {
        if self.out.len() > 200 {
            return Err("too many paths".into());
        }
        self.walk(p, b, from)
    }
}

pub fn looped(f: &Fun) -> bool {
    fn go(f: &Fun, b: usize, on: &mut Vec<u8>) -> bool {
        on[b] = 1;
        for s in f.blocks[b].term.succs() {
            if on[s] == 1 || on[s] == 0 && go(f, s, on) {
                return true;
            }
        }
        on[b] = 2;
        false
    }
    go(f, 0, &mut vec![0; f.blocks.len()])
}

/// The question whether `a` and `b` can differ; `Err`: not one this can ask.
pub fn ask(w: &Game, a: &Fun, b: &Fun) -> Result<String, String> {
    if looped(a) || looped(b) {
        return Err("has a loop".into());
    }
    let (mut s, mut free, mut n) = (String::new(), BTreeSet::new(), 0);
    let mut paths = vec![];
    let mut tables = BTreeSet::new();
    for f in [a, b] {
        let mut side = Side {
            w,
            f,
            s: &mut s,
            free: &mut free,
            n: &mut n,
            out: vec![],
            tables: BTreeSet::new(),
        };
        let p = Path {
            guard: vec![],
            mem: "mem".into(),
            frame: HashMap::new(),
            env: HashMap::new(),
            calls: vec![],
            ret: vec![],
            leaves: vec![],
        };
        side.walk(p, 0, usize::MAX)?;
        paths.push(side.out);
        tables.extend(side.tables);
    }
    let differ = |x: &X, y: &X| -> Result<Option<String>, String> {
        Ok(match (x, y) {
            (x, y) if x == y => None,
            (X::Sp(_), _) | (_, X::Sp(_)) => return Err("a stack address goes somewhere".into()),
            _ => Some(format!("(not (= {} {}))", text(x)?, text(y)?)),
        })
    };
    let mut any = vec![];
    if paths[0].len() * paths[1].len() > 6000 {
        return Err("too many paths".into());
    }
    let mut at = 0;
    for p in &paths[0] {
        for q in &paths[1] {
            let mut d: Vec<String> = vec![];
            for (x, y) in p.leaves.iter().chain(&q.leaves) {
                match (x, y) {
                    (X::Sp(a), X::Sp(b)) if a == b => {}
                    _ => d.extend(differ(x, y)?),
                }
            }
            let mut memory = |x: &str, y: &str, d: &mut Vec<String>| {
                if x != y {
                    at += 1;
                    d.push(format!("(not (= (select {x} at{at}) (select {y} at{at})))"));
                }
            };
            for (x, y) in p.calls.iter().zip(&q.calls) {
                d.extend(differ(&x.0, &y.0)?);
                for (a, b) in x.1.iter().zip(&y.1) {
                    d.extend(differ(a, b)?);
                }
                memory(&x.2, &y.2, &mut d);
            }
            if p.calls.len() != q.calls.len() {
                d.push("true".into());
            }
            for (x, y) in p.ret.iter().zip(&q.ret) {
                d.extend(differ(x, y)?);
            }
            memory(&p.mem, &q.mem, &mut d);
            if d.is_empty() {
                continue;
            }
            any.push(format!(
                "(and true {} {} (or false {}))",
                p.guard.join(" "),
                q.guard.join(" "),
                d.join(" ")
            ));
        }
    }
    let mut head = String::from(
        "(set-logic QF_ABV)\n(declare-const mem (Array (_ BitVec 32) (_ BitVec 8)))\n",
    );
    for i in 0..paths
        .iter()
        .flatten()
        .map(|p| p.calls.len())
        .max()
        .unwrap_or(0)
    {
        let _ = writeln!(
            head,
            "(declare-const m{i} (Array (_ BitVec 32) (_ BitVec 8)))"
        );
    }
    for v in &free {
        let _ = writeln!(head, "(declare-const {v} (_ BitVec 32))");
    }
    // ROM stays as it is.
    let mems = head.matches("(Array ").count();
    for m in (0..mems).map(|i| {
        if i == 0 {
            "mem".to_string()
        } else {
            format!("m{}", i - 1)
        }
    }) {
        for t in &tables {
            for a in *t..*t + 256 {
                if let Some(&b) = w.rom.get((a - 0x0800_0000) as usize) {
                    let _ = writeln!(head, "(assert (= (select {m} #x{a:08x}) #x{b:02x}))");
                }
            }
        }
    }
    for i in 1..=at {
        let _ = writeln!(head, "(declare-const at{i} (_ BitVec 32))");
    }
    Ok(format!(
        "{head}{s}(assert (or false {}))\n(check-sat)\n",
        any.join("\n")
    ))
}

/// `Some(true)`: they can't differ; `Some(false)`: they can; `None`: no
/// answer in time.
pub fn solve(q: &str, tag: &str, secs: u32) -> Option<bool> {
    let p = std::env::temp_dir().join(format!("gbaa-read-{}-{tag}.smt2", std::process::id()));
    std::fs::write(&p, q).unwrap();
    let o = std::process::Command::new(std::env::var("Z3").unwrap_or("z3".into()))
        .args([format!("-T:{secs}"), "-memory:1500".into()])
        .arg(&p)
        .output()
        .expect("z3");
    let _ = std::fs::remove_file(&p);
    let o = String::from_utf8_lossy(&o.stdout).to_string();
    match o.lines().next() {
        Some("unsat") => Some(true),
        Some("sat") => Some(false),
        Some("timeout" | "unknown") => None,
        _ => {
            eprintln!("z3 {tag}: {}", o.lines().next().unwrap_or("nothing"));
            None
        }
    }
}
