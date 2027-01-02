//! What a checking run starts from: made-up arguments and memory that the
//! function can work with. Random words as addresses lead nowhere, so the
//! values say what each argument, result and loaded word is for
//! ([`Roles`]), and a word found missing on the way is put in the input
//! ([`Learned`]).

use crate::arm::START;
use crate::check::JUNK;
use crate::mem::{Mem, stack};
use crate::value::{Bin, Cpu, Fun, Op, To, V, W};
use crate::view::{Typed, View, World};
use crate::word::pointer;
use codegen::types::Ty;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone)]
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

/// What a word is to the addresses made from it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Use {
    /// Added to one.
    Offset,
    /// Where it starts.
    Base,
    /// None: it goes into the CPU's status, whose mode it has.
    Status,
}

/// A use, and what the address must be a multiple of.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Role {
    pub of: Use,
    pub align: u32,
}

impl Role {
    fn and(self, o: Role) -> Role {
        Role {
            of: self.of.max(o.of),
            align: self.align.max(o.align),
        }
    }
    /// Whether `v` can play it.
    pub fn fits(self, v: u32) -> bool {
        match self.of {
            Use::Status => v & 0x3f == START,
            Use::Offset => v.is_multiple_of(self.align),
            Use::Base => v.is_multiple_of(self.align) && (pointer(v) || stack(v)),
        }
    }
}

/// The roles of what comes into a function from outside.
#[derive(Clone, Debug, Default)]
pub struct Roles {
    pub params: BTreeMap<usize, Role>,
    /// By the function called; `None`: a call through a pointer.
    pub results: BTreeMap<Option<u32>, Role>,
    /// By the address of the load.
    pub loads: BTreeMap<u32, Role>,
}

/// Whether `v` is surely a distance and no address.
fn distance(f: &Fun, v: V) -> bool {
    match f.ops[v] {
        Op::Bin(Bin::Shl | Bin::Mul | Bin::Shr | Bin::Sar | Bin::And, ..) => true,
        Op::Bits { .. } | Op::Neg(_) | Op::Rel(..) | Op::LNot(_) => true,
        Op::Load(w, _) => w != W::W,
        Op::Const(c) => !pointer(c),
        _ => false,
    }
}

impl Roles {
    pub fn of(f: &Fun) -> Roles {
        let mut r = Roles::default();
        let effs = || f.live_blocks().flat_map(|b| f.blocks[b].effs.iter());
        let named: BTreeSet<u32> = effs()
            .filter_map(|&e| match f.ops[e] {
                Op::Call(To::Fn(k), _) => Some(k),
                _ => None,
            })
            .collect();
        for &k in &named {
            // So that a result with no role isn't taken for a pointer call's.
            r.results.insert(
                Some(k),
                Role {
                    of: Use::Offset,
                    align: 1,
                },
            );
        }
        // Once to find what surely is an address, once to tell apart the
        // two halves of a sum where neither shows it.
        let mut sure = BTreeSet::new();
        for _ in 0..2 {
            let mut seen = BTreeSet::new();
            for &e in effs() {
                if let Op::Load(w, a) | Op::Store(w, a, _) = f.ops[e] {
                    let role = Role {
                        of: Use::Base,
                        align: w.bytes(),
                    };
                    r.walk(f, a, role, &mut seen, &mut sure);
                }
                if let Op::Call(To::Cpu(Cpu::SetCpsr), args) = &f.ops[e] {
                    let role = Role {
                        of: Use::Status,
                        align: 1,
                    };
                    r.walk(f, args[0], role, &mut seen, &mut sure);
                }
            }
        }
        r
    }

    fn walk(
        &mut self,
        f: &Fun,
        v: V,
        role: Role,
        seen: &mut BTreeSet<(V, Role)>,
        sure: &mut BTreeSet<V>,
    ) {
        if !seen.insert((v, role)) {
            return;
        }
        let offset = Role {
            of: Use::Offset,
            ..role
        };
        match &f.ops[v] {
            Op::Bin(Bin::Add, a, b) if role.of == Use::Base => {
                let (a, b) = (*a, *b);
                let fixed = |v: V| matches!(f.ops[v], Op::Sp(_)) || f.konst(v).is_some_and(pointer);
                let (base, off) = if fixed(a) || distance(f, b) {
                    (a, b)
                } else if fixed(b) || distance(f, a) || sure.contains(&b) && !sure.contains(&a) {
                    (b, a)
                } else {
                    // Neither shows it: the first, as code is written.
                    self.walk(f, a, role, seen, &mut BTreeSet::new());
                    self.walk(f, b, offset, seen, sure);
                    return;
                };
                self.walk(f, base, role, seen, sure);
                self.walk(f, off, offset, seen, sure);
            }
            Op::Bin(Bin::Add, a, b) => {
                self.walk(f, *a, role, seen, sure);
                self.walk(f, *b, role, seen, sure);
            }
            Op::Bin(Bin::Sub, a, b) => {
                self.walk(f, *a, role, seen, sure);
                self.walk(f, *b, offset, seen, sure);
            }
            Op::Copy(a) => self.walk(f, *a, role, seen, sure),
            Op::Bits { v, lo: 0, .. } if role.of == Use::Status => {
                self.walk(f, *v, role, seen, sure)
            }
            Op::Bin(Bin::And | Bin::Or, a, b) if role.of == Use::Status => {
                self.walk(f, *a, role, seen, sure);
                self.walk(f, *b, role, seen, sure);
            }
            // Of a half at an address that may be odd.
            Op::Bin(Bin::And, a, b)
                if role.of == Use::Base && f.konst(*b) == Some(!1) && !f.seen.odd.is_empty() =>
            {
                self.walk(f, *a, Role { align: 1, ..role }, seen, sure)
            }
            Op::Sel(_, a, b) => {
                self.walk(f, *a, role, seen, sure);
                self.walk(f, *b, role, seen, sure);
            }
            Op::Phi(a) => {
                for x in a {
                    self.walk(f, x.1, role, seen, sure);
                }
            }
            Op::Bits { v, lo: 0, n, .. } if *n >= 16 => self.walk(f, *v, offset, seen, sure),
            op => {
                if role.of == Use::Base {
                    sure.insert(v);
                }
                let to = match op {
                    Op::Param(n) => self.params.entry(*n).or_insert(role),
                    Op::Call(To::Fn(k), _) => self.results.entry(Some(*k)).or_insert(role),
                    Op::Call(To::Ptr(_), _) => self.results.entry(None).or_insert(role),
                    Op::Load(w, _) => {
                        let Some(&at) = f.at.get(&v) else { return };
                        let role = if *w == W::W { role } else { offset };
                        let to = self.loads.entry(at).or_insert(role);
                        *to = to.and(role);
                        return;
                    }
                    _ => return,
                };
                *to = to.and(role);
            }
        }
    }

    pub fn result(&self, to: u32) -> Option<Role> {
        let named = self.results.get(&Some(to));
        named.or_else(|| self.results.get(&None)).copied()
    }
}

/// How many calls a run makes at most.
pub const CALLS: usize = 300;

/// Which word is where nothing has set one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Junk {
    /// Any.
    Drawn,
    /// Every bit of that the other way.
    Turned,
    /// On the stack every bit of that the other way, and in a register that.
    Below,
    /// The same with 0.
    Zeros,
    /// Another.
    Other,
    /// In a register every bit of that the other way, and on the stack that.
    Registers,
    /// In a register, what a variable of ours has that nothing set.
    Ours,
}

/// What a run starts from, and what its calls do.
#[derive(Clone)]
pub struct Input {
    pub params: Vec<u32>,
    /// Bytes changed from the base state.
    pub pokes: Vec<(u32, W, u32)>,
    pub seed: u64,
    /// What is in registers and stack words nothing has set.
    pub junk: u64,
    /// Another word in place of each of them: what comes out otherwise goes
    /// by it.
    pub junk_is: Junk,
    /// Not 0: what [`Mem::fresh`] is.
    pub fresh: u64,
    /// The code stays in a loop that does nothing more.
    pub stays: bool,
    /// Not 0: what is in place of the arguments, and the bits of them, that
    /// the function isn't said to look at.
    pub unsaid: u64,
    /// Run callees for real, in the interpreter (else they give made-up
    /// results and change what the function read).
    pub real: bool,
    /// Only those that are lent something of the frame, and see which can't be
    /// ([`crate::lent`]).
    pub lends: bool,
    /// The calls from this one on give 0 and do nothing.
    pub until: usize,
    /// Made-up callees change little of what the function reads, and that
    /// starts small: the last tries at one that goes astray otherwise.
    pub calm: bool,
    /// The run is over at the call after this many.
    pub calls: usize,
    /// Words set on purpose: they stay even where an address is asked for.
    pub held: BTreeSet<u32>,
    /// What its calls gave, once a run has made it up.
    pub gave: Vec<Gave>,
}

impl Input {
    /// The next word for a register that nothing has set.
    pub fn unset(&self, r: &mut Rng) -> u32 {
        match self.junk_is {
            Junk::Ours => {
                r.word();
                JUNK
            }
            Junk::Below | Junk::Zeros => r.word(),
            Junk::Registers => !r.word(),
            _ => self.unset_stack(r),
        }
    }

    /// The next one for the stack, where ours has what the code has.
    pub fn unset_stack(&self, r: &mut Rng) -> u32 {
        let x = r.word();
        match self.junk_is {
            Junk::Turned | Junk::Below => !x,
            Junk::Zeros => 0,
            Junk::Other => Rng(x as u64 | 1 << 40).word(),
            Junk::Drawn | Junk::Ours | Junk::Registers => x,
        }
    }
}

/// What a made-up callee gives and does.
#[derive(Clone, Debug, Default)]
pub struct Gave {
    /// Who gave it: on another way through the function the same call may be
    /// someone else's.
    pub to: u32,
    /// Each where the function leaves it ([`crate::value::Sig::gives`]).
    pub gives: Vec<u32>,
    pub puts: Vec<(u32, u8)>,
}

/// What earlier runs of a function found out about the memory it uses.
#[derive(Clone, Debug, Default)]
pub struct Learned {
    /// RAM it loads.
    pub hot: BTreeSet<(u32, W)>,
    /// Words it makes addresses from.
    pub roles: BTreeMap<u32, (W, Role)>,
}

/// Made-up words for one function.
#[derive(Clone)]
pub struct Maker<'a> {
    pub w: &'a World<'a>,
    pub v: &'a View,
    pub roles: Roles,
    /// Numbers that matter to it: those in its code, and their like.
    pub own: Vec<u32>,
    /// Those and the ones that matter to any code.
    pub dict: Vec<u32>,
    pub seen: Learned,
    /// Whether no argument is a device's address that no caller is seen to
    /// make one.
    pub memory: bool,
}

/// One of a few places, so that what one run finds the next run hits.
pub fn slot(r: &mut Rng) -> u32 {
    0x0200_4000 + (r.word() % 8) * 0x200
}

impl<'a> Maker<'a> {
    pub fn new(w: &'a World<'a>, v: &'a View) -> Maker<'a> {
        let f = &v.fun;
        let mut own = vec![];
        let live = f.live();
        for (v, op) in f.ops.iter().enumerate() {
            if live[v]
                && let Op::Const(c) = op
                && !pointer(*c)
            {
                own.extend([*c, c.wrapping_add(1), c.wrapping_sub(1)]);
            }
        }
        for b in f.live_blocks() {
            if let crate::value::Term::Switch(_, c, _) = &f.blocks[b].term {
                own.extend(c.iter().map(|c| c.0));
            }
        }
        own.sort();
        own.dedup();
        let any = [0, 1, 2, 3, 4, 7, 8, 0x10, 0x7f, 0x80, 0xff];
        let wide = [0x7fff, 0x8000, 0xffff, 0xffff_ffff, 0x8000_0000];
        let dict = own.iter().chain(&any).chain(&wide).copied().collect();
        Maker {
            w,
            v,
            roles: Roles::of(f),
            own,
            dict,
            seen: Learned::default(),
            memory: false,
        }
    }

    /// A number worth trying.
    pub fn any(&self, r: &mut Rng) -> u32 {
        match r.below(4) {
            0 => r.word(),
            1 if !self.own.is_empty() => r.one(&self.own),
            _ => r.one(&self.dict),
        }
    }

    /// `v`, or what stands in for it in this role.
    pub fn play(&self, r: &mut Rng, role: Role, v: u32) -> u32 {
        if role.fits(v) {
            return v;
        }
        match role.of {
            Use::Base => slot(r),
            Use::Offset => v % 0x100 / role.align * role.align,
            Use::Status => v & !0x3f | START,
        }
    }

    /// `v` as a function returning C type `ty` leaves it in r0.
    pub fn of_type(&self, r: &mut Rng, ty: &Typed, v: u32) -> u32 {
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

    fn pointer_to(&self, r: &mut Rng, ty: &Typed) -> u32 {
        if ty.to().is_none() {
            return if ty.c.contains("(*)(") {
                0x0800_0401 + (r.word() & 0xff) * 4
            } else {
                slot(r)
            };
        }
        // An object of that type the game has.
        let have = &ty.have;
        if have.is_empty() || r.word() & 3 == 0 {
            return slot(r);
        }
        let (a, n, s) = r.one(have);
        a + s * (r.word() % n.max(1))
    }

    /// What goes in the word at `a`, which addresses are made from: the
    /// same in every try of a run.
    fn lead(&self, seed: u64, a: u32, role: Role) -> u32 {
        let mut r = Rng(seed ^ (a as u64) << 20 ^ 0x77);
        if role.of == Use::Status {
            return r.word() & 0xc0 | START;
        }
        // Lists end, some runs sooner than others.
        let null = [0, 1, 4][(seed % 3) as usize];
        if role.of == Use::Base && r.below(8) < null {
            return 0;
        }
        if role.of == Use::Base
            && let Some(d) = self.w.word(a)
            && r.below(2) == 0
        {
            return r.one(&d.iter().copied().collect::<Vec<u32>>());
        }
        let v = r.one(&self.dict);
        self.play(&mut r, role, v)
    }

    /// A device's address for argument `n`: one that a caller gives it
    /// (`known`), or now and then any, where it is one to something nobody
    /// says is in RAM.
    fn device(
        &self,
        r: &mut Rng,
        known: Option<&BTreeSet<u32>>,
        n: usize,
        key: u32,
    ) -> Option<u32> {
        if let Some(d) = known.filter(|d| !d.is_empty()) {
            let d: Vec<u32> = d.iter().copied().collect();
            return (r.below(2) == 0).then(|| r.one(&d));
        }
        let role = self.roles.params.get(&n).filter(|p| p.of == Use::Base)?;
        let ty = self.v.param(key, n).and_then(Typed::to);
        let plain = ty.is_none_or(|t| matches!(t, Ty::U8 | Ty::U16 | Ty::U32 | Ty::I16 | Ty::I32));
        let at = 0x0400_0000 + r.word() % 0x200 / role.align * role.align;
        let sure = self.memory || self.v.given.get(n).is_some_and(|g| g.memory);
        (plain && !sure && r.below(16) == 0).then_some(at)
    }

    /// A run loaded a word for an address and it was none.
    pub fn learn(&mut self, i: &mut Input, a: u32, w: W, role: Role) {
        let role = self.seen.roles.get(&a).map_or(role, |o| role.and(o.1));
        self.seen.roles.insert(a, (w, role));
        i.pokes.push((a, w, self.lead(i.seed, a, role)));
    }

    /// A pointer of type `ty`, where it is one: what it says of a value is
    /// a way to choose it here, and no promise, so not always.
    pub fn maybe_pointer(&self, r: &mut Rng, ty: Option<&Typed>) -> Option<u32> {
        let ty = ty.filter(|t| t.c.contains('*'))?;
        (r.below(4) != 0).then(|| self.pointer_to(r, ty))
    }

    /// Makes the calls of `i` change little, and what it is known to read
    /// small where that is no address: loops counted by memory end.
    pub fn calm(&self, i: &mut Input, r: &mut Rng, mem: &mut Mem) {
        i.calm = true;
        for &(a, w) in &self.seen.hot {
            if !self.seen.roles.contains_key(&a) && !pointer(mem.load(w, a)) {
                i.pokes.push((a, w, r.word() % 16));
            }
        }
    }

    /// Inputs for one run of the function at `key` with `n` parameters.
    /// `typed`: which are only ever what their type says.
    pub fn input(
        &self,
        (key, n): (u32, usize),
        typed: &dyn Fn(usize) -> bool,
        r: &mut Rng,
        mem: &mut Mem,
        real: bool,
    ) -> Input {
        let mut param = |n: usize| {
            if let Some(d) = self.device(r, self.v.given.get(n).map(|g| &g.devices), n, key) {
                return d;
            }
            let v = match r.below(3) {
                0 => r.word(),
                1 => r.word() % 16,
                _ => r.one(&self.dict),
            };
            let ty = self.v.param(key, n);
            let v = match (self.maybe_pointer(r, ty), ty) {
                (Some(p), _) => p,
                (_, Some(t)) if typed(n) => self.of_type(r, t, v),
                (_, None) if r.below(3) == 0 => slot(r),
                _ => v,
            };
            match self.roles.params.get(&n) {
                Some(p) if p.of == Use::Base && r.below(10) == 0 => 0,
                Some(&p) => {
                    let a = self.play(r, p, v);
                    let odd = p.of == Use::Base && p.align == 1 && !self.v.fun.seen.odd.is_empty();
                    a | (odd && r.below(2) == 0) as u32
                }
                None => v,
            }
        };
        let places = &self.v.fun.sig.params;
        let fits = |n: usize| places.get(n).map_or(!0, |p| p.at.mask());
        let params = (0..n).map(|n| param(n) & fits(n)).collect();
        let seed = (r.word() as u64) << 32 | r.word() as u64;
        let mut pokes = vec![];
        let hot: Vec<(u32, W)> = self.seen.hot.iter().copied().collect();
        if !hot.is_empty() {
            for _ in 0..r.below(1 + hot.len().min(12)) {
                let (a, w) = r.one(&hot);
                if pointer(mem.load(w, a)) && r.below(12) != 0 {
                    continue;
                }
                pokes.push((a, w, self.any(r)));
            }
        }
        for (&a, &(w, role)) in &self.seen.roles {
            if !stack(a) {
                pokes.push((a, w, self.lead(seed, a, role)));
            }
        }
        Input {
            params,
            pokes,
            seed,
            junk: (r.word() as u64) << 32 | r.word() as u64,
            junk_is: Junk::Drawn,
            lends: false,
            fresh: 0,
            stays: false,
            unsaid: 0,
            real,
            until: usize::MAX,
            calm: false,
            calls: CALLS,
            held: BTreeSet::new(),
            gave: vec![],
        }
    }
}
