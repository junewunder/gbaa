//! The deterministic rewrites of the value level, run to a fixed point.
//! Each is general (compiler idioms and arithmetic, no game's names or
//! addresses) and counted by name in [`Fun::fired`].

use crate::game::Game;
use crate::mem::Quick;
use crate::value::{At, Bin, Cpu, Fun, Obj, Op, Rel, Term, To, V, W};
pub use crate::word::{eval_bin, eval_rel, mask};
use std::collections::{BTreeSet, HashMap};

/// Which bits of each value may be set: the least fixed point, so a loop's
/// counter is found from its start, its step and its mask.
pub fn maybe_bits(f: &Fun, narrow: &dyn Fn(&Fun, V) -> u32) -> Vec<u32> {
    let live = f.live();
    let order: Vec<V> = (0..f.ops.len()).filter(|&v| live[v]).collect();
    let mut m = vec![0u32; f.ops.len()];
    for round in 0.. {
        let mut changed = false;
        for &v in &order {
            let g = |x: V| m[x];
            let k = |x: V| f.konst(x);
            let full = |x: u32| {
                if x == 0 {
                    0
                } else {
                    !0u32 >> x.leading_zeros()
                }
            };
            let x = match &f.ops[v] {
                Op::Const(c) => *c,
                Op::Load(w, _) => w.mask(),
                Op::Call(To::Cpu(Cpu::Cpsr | Cpu::Spsr), _) => 0xff,
                Op::Bits { v, lo, n, signed } => {
                    let b = g(*v) >> lo & mask(*n);
                    if *signed && b >> (n - 1) & 1 != 0 {
                        b | !mask(*n)
                    } else {
                        b
                    }
                }
                Op::Bin(o, a, b) => {
                    let (x, y) = (g(*a), g(*b));
                    match (o, k(*b)) {
                        (Bin::And, _) => x & y,
                        (Bin::Or | Bin::Xor, _) => x | y,
                        (Bin::Shl, Some(c)) if c < 32 => x << c,
                        (Bin::Shr, Some(c)) if c < 32 => x >> c,
                        (Bin::Shr, _) => full(x),
                        (Bin::Sar, Some(c)) if c < 32 && x >> 31 == 0 => x >> c,
                        (Bin::Add, _) => {
                            let s = full(x) as u64 + full(y) as u64;
                            if s >> 32 != 0 { !0 } else { full(s as u32) }
                        }
                        (Bin::Mul, _) => {
                            let s = full(x) as u64 * full(y) as u64;
                            if s >> 32 != 0 { !0 } else { full(s as u32) }
                        }
                        (Bin::URem, _) => full(x) & full(y),
                        (Bin::UDiv, _) => full(x),
                        (Bin::SDiv, _) if (x | y) >> 31 == 0 => full(x),
                        (Bin::SRem, _) if (x | y) >> 31 == 0 => full(x) & full(y),
                        _ => !0,
                    }
                }
                Op::LNot(_) | Op::Rel(..) | Op::Carry(..) | Op::Over(..) | Op::ShCarry { .. } => 1,
                Op::Sel(_, a, b) => g(*a) | g(*b),
                Op::Phi(a) => a.iter().fold(0, |s, x| s | g(x.1)),
                Op::Copy(a) => g(*a),
                _ => !0,
            } & narrow(f, v);
            let mut x = x | m[v];
            // A counter that grows a bit a round goes to its limit at once.
            if x != m[v] {
                if round > 36 && matches!(f.ops[v], Op::Phi(_)) {
                    x = narrow(f, v);
                }
                if x != m[v] {
                    m[v] = x;
                    changed = true;
                }
            }
        }
        if !changed {
            break;
        }
    }
    m
}

/// Which bits of each value something looks at.
pub fn needed_bits(g: &Game, f: &Fun) -> Vec<u32> {
    let live = f.live();
    let mut m = vec![0u32; f.ops.len()];
    let mut work: Vec<(V, u32)> = vec![];
    for b in f.live_blocks() {
        work.extend(f.blocks[b].term.uses().iter().map(|&v| (v, !0)));
        for &e in f.blocks[b].effs.iter().filter(|&&e| live[e]) {
            match &f.ops[e] {
                Op::Store(w, a, x) => work.extend([(*a, !0), (*x, w.mask())]),
                Op::Call(To::Fn(k), args) => {
                    let ps = g.sigs.get(k).map_or(&[][..], |s| &s.params);
                    let bits = |i: usize| ps.get(i).map_or(!0, |p| p.bits);
                    work.extend(args.iter().enumerate().map(|(i, &a)| (a, bits(i))));
                }
                op => work.extend(op.uses().iter().map(|&v| (v, !0))),
            }
        }
    }
    while let Some((v, n)) = work.pop() {
        let new = n & !m[v];
        if new == 0 {
            continue;
        }
        m[v] |= n;
        let n = m[v];
        // Carries go up only.
        let below = !0u32 >> n.leading_zeros();
        let k = |x: V| f.konst(x);
        match f.ops[v] {
            Op::Copy(a) | Op::Not(a) => work.push((a, n)),
            Op::Neg(a) => work.push((a, below)),
            Op::Phi(ref a) => work.extend(a.iter().map(|x| (x.1, n))),
            Op::Sel(c, a, b) => work.extend([(c, !0), (a, n), (b, n)]),
            Op::Bits {
                v: a,
                lo,
                n: wide,
                signed,
            } => {
                let sign = signed && n & !mask(wide) != 0;
                let top = (sign as u32) << (wide - 1);
                work.push((a, (n & mask(wide) | top) << lo));
            }
            Op::Bin(o, a, b) => match (o, k(b)) {
                (Bin::And, Some(c)) => work.push((a, n & c)),
                (Bin::Or, Some(c)) => work.push((a, n & !c)),
                (Bin::And | Bin::Or | Bin::Xor, _) => work.extend([(a, n), (b, n)]),
                (Bin::Add | Bin::Sub | Bin::Mul, _) => work.extend([(a, below), (b, below)]),
                (Bin::Shl, Some(c)) if c < 32 => work.push((a, n >> c)),
                (Bin::Shr, Some(c)) if c < 32 => work.push((a, n << c)),
                (Bin::Sar, Some(c)) if c < 32 => {
                    let sign = n & !(!0u32 >> c) != 0;
                    work.push((a, n << c | (sign as u32) << 31));
                }
                _ => work.extend([(a, !0), (b, !0)]),
            },
            // What it uses is asked for already.
            ref op if op.is_effect() => {}
            ref op => work.extend(op.uses().iter().map(|&v| (v, !0))),
        }
    }
    m
}

/// Whether `v` fits a signed `n`-bit integer.
pub fn fits_signed(f: &Fun, m: &[u32], v: V, n: u8, seen: &mut Vec<V>) -> bool {
    if seen.contains(&v) {
        return true;
    }
    if n < 32 && m[v] >> (n - 1) == 0 && !matches!(f.ops[v], Op::Undef(_)) {
        return true;
    }
    match &f.ops[v] {
        Op::Const(c) => {
            let s = *c as i32 as i64;
            (-(1i64 << (n - 1))..1i64 << (n - 1)).contains(&s)
        }
        Op::Bits {
            n: k, signed: true, ..
        } => *k <= n,
        Op::Undef(_) => true,
        Op::Phi(a) => {
            seen.push(v);
            a.iter().all(|x| fits_signed(f, m, x.1, n, seen))
        }
        Op::Sel(_, a, b) => fits_signed(f, m, *a, n, seen) && fits_signed(f, m, *b, n, seen),
        _ => n >= 32,
    }
}

pub fn is_bool(f: &Fun, v: V) -> bool {
    match &f.ops[v] {
        Op::Rel(..) | Op::LNot(_) | Op::Carry(..) | Op::Over(..) | Op::ShCarry { .. } => true,
        Op::Bin(Bin::And | Bin::Or | Bin::Xor, a, b) => is_bool(f, *a) && is_bool(f, *b),
        Op::Sel(_, a, b) => is_bool(f, *a) && is_bool(f, *b),
        Op::Const(c) => *c < 2,
        _ => false,
    }
}

pub struct Rules<'a> {
    pub w: &'a Game,
}

impl Rules<'_> {
    /// Run every rule until none fires.
    pub fn run(&self, f: &mut Fun) {
        for _ in 0..60 {
            f.clean();
            let mut changed = self.number(f);
            let m = maybe_bits(f, &|f, v| self.w.narrow(f, v));
            let live = f.live();
            for v in 0..live.len() {
                if !live[v] {
                    continue;
                }
                if let Some((rule, op)) = self.step(f, &m, v)
                    && f.ops[v] != op
                {
                    f.ops[v] = op;
                    *f.fired.entry(rule).or_default() += 1;
                    changed = true;
                }
            }
            f.resolve();
            changed |= one_value(f);
            changed |= self.signed_phis(f);
            changed |= self.control(f);
            if !changed {
                break;
            }
        }
        f.clean();
    }

    /// The flags that no rule has made a comparison of, worked out from what
    /// they are the flags of.
    pub fn flags(&self, f: &mut Fun) {
        use Bin::*;
        let live = f.live();
        let mut any = false;
        for v in (0..live.len()).filter(|&v| live[v]) {
            let bit = |v: V, lo: u8| Op::Bits {
                v,
                lo,
                n: 1,
                signed: false,
            };
            let op = match f.ops[v].clone() {
                Op::Over(a, b, c) => {
                    let (s, b) = self.sum(f, a, b, c);
                    // It has another sign than both, or as a difference than
                    // the first of two that don't have one sign.
                    let (x, y) = match b {
                        Ok(b) => (f.add(Op::Bin(Xor, a, s)), f.add(Op::Bin(Xor, b, s))),
                        Err(y) => (f.add(Op::Bin(Xor, a, y)), f.add(Op::Bin(Xor, a, s))),
                    };
                    bit(f.add(Op::Bin(And, x, y)), 31)
                }
                Op::Carry(a, b, c) => {
                    let s = f.add(Op::Bin(Add, a, b));
                    let s = f.add(Op::Bin(Add, s, c));
                    let (both, one) = (f.add(Op::Bin(And, a, b)), f.add(Op::Bin(Or, a, b)));
                    let s = f.add(Op::Not(s));
                    let one = f.add(Op::Bin(And, one, s));
                    bit(f.add(Op::Bin(Or, both, one)), 31)
                }
                Op::ShCarry {
                    kind,
                    v: x,
                    amt,
                    cin,
                } => {
                    let low = f.add(Op::Const(0xff));
                    let n = f.add(Op::Bin(And, amt, low));
                    let (zero, one) = (f.add(Op::Const(0)), f.add(Op::Const(1)));
                    let last = match kind {
                        0 => {
                            let all = f.add(Op::Const(32));
                            let by = f.add(Op::Bin(Sub, all, n));
                            bit(f.add(Op::Bin(Shr, x, by)), 0)
                        }
                        3 => bit(f.add(Op::Bin(Ror, x, n)), 31),
                        _ => {
                            let by = f.add(Op::Bin(Sub, n, one));
                            let to = if kind == 1 { Shr } else { Sar };
                            bit(f.add(Op::Bin(to, x, by)), 0)
                        }
                    };
                    let last = f.add(last);
                    let none = f.add(Op::Rel(Rel::Eq, n, zero));
                    Op::Sel(none, cin, last)
                }
                _ => continue,
            };
            f.ops[v] = op;
            any = true;
        }
        if any {
            *f.fired.entry("flags worked out").or_default() += 1;
            self.run(f);
        }
    }

    /// `a + b + c`, and `b`; or where that is `a - y`, `y`.
    fn sum(&self, f: &mut Fun, a: V, b: V, c: V) -> (V, Result<V, V>) {
        use Bin::*;
        if f.konst(c) == Some(1) {
            let y = self.unnot(f, b);
            return (f.add(Op::Bin(Sub, a, y)), Err(y));
        }
        let s = f.add(Op::Bin(Add, a, b));
        (f.add(Op::Bin(Add, s, c)), Ok(b))
    }

    /// A narrow loop variable that everything reads as signed, kept signed:
    /// C's `s16 i`, which the compiler counts with `lsl; lsr`.
    fn signed_phis(&self, f: &mut Fun) -> bool {
        let live = f.live();
        let mut users: HashMap<V, Vec<V>> = HashMap::new();
        for v in (0..live.len()).filter(|&v| live[v]) {
            for u in f.ops[v].uses() {
                users.entry(u).or_default().push(v);
            }
        }
        let ends: BTreeSet<V> = f
            .live_blocks()
            .flat_map(|b| f.blocks[b].term.uses())
            .collect();
        let phis: Vec<V> = f
            .live_blocks()
            .flat_map(|b| f.blocks[b].phis.clone())
            .collect();
        let mut changed = false;
        for p in phis {
            let Op::Phi(args) = f.ops[p].clone() else {
                continue;
            };
            let n = args.iter().find_map(|a| match f.ops[a.1] {
                Op::Bits {
                    lo: 0,
                    n: n @ (8 | 16),
                    signed: false,
                    ..
                } => Some(n),
                _ => None,
            });
            let Some(n) = n else { continue };
            let arg = |v: V| match f.ops[v] {
                Op::Const(c) => c < 1 << (n - 1),
                Op::Bits {
                    lo: 0,
                    n: k,
                    signed: false,
                    ..
                } => {
                    k == n
                        && !ends.contains(&v)
                        && users.get(&v).is_none_or(|u| u.iter().all(|&u| u == p))
                }
                _ => false,
            };
            if ends.contains(&p) || !args.iter().all(|a| arg(a.1)) {
                continue;
            }
            // Read only by its low bits, and somewhere with its sign.
            let mut signed = false;
            let mut low = |v: V, depth: u8| -> bool {
                fn go(
                    f: &Fun,
                    users: &HashMap<V, Vec<V>>,
                    ends: &BTreeSet<V>,
                    v: V,
                    n: u8,
                    d: u8,
                    signed: &mut bool,
                ) -> bool {
                    users
                        .get(&v)
                        .into_iter()
                        .flatten()
                        .all(|&u| match f.ops[u] {
                            Op::Bits {
                                lo: 0,
                                n: k,
                                signed: s,
                                ..
                            } if k <= n => {
                                *signed |= s && k == n;
                                true
                            }
                            Op::Bin(Bin::Add | Bin::Sub | Bin::Mul, ..) if d < 4 => {
                                !ends.contains(&u) && go(f, users, ends, u, n, d + 1, signed)
                            }
                            _ => false,
                        })
                }
                go(f, &users, &ends, v, n, depth, &mut signed)
            };
            if !low(p, 0) || !signed {
                continue;
            }
            for (i, a) in args.iter().enumerate() {
                if let Op::Bits { v, .. } = f.ops[a.1] {
                    let x = f.add(Op::Bits {
                        v,
                        lo: 0,
                        n,
                        signed: true,
                    });
                    if let Op::Phi(a) = &mut f.ops[p] {
                        a[i].1 = x;
                    }
                }
            }
            *f.fired.entry("a signed loop variable").or_default() += 1;
            changed = true;
        }
        changed
    }

    /// One value for each pure expression.
    fn number(&self, f: &mut Fun) -> bool {
        let mut changed = false;
        loop {
            let live = f.live();
            let mut seen: HashMap<&Op, V, Quick> = HashMap::default();
            let mut same_as: Vec<(V, V)> = vec![];
            for v in 0..f.ops.len() {
                if !live[v]
                    || f.ops[v].is_effect()
                    || matches!(f.ops[v], Op::Copy(_) | Op::Undef(_))
                {
                    continue;
                }
                // Phis of one block with the same arguments are one.
                if let Some(&o) = seen.get(&f.ops[v]) {
                    if matches!(f.ops[v], Op::Phi(_)) {
                        let same = f
                            .blocks
                            .iter()
                            .any(|b| b.phis.contains(&v) && b.phis.contains(&o));
                        if !same {
                            continue;
                        }
                    }
                    same_as.push((v, o));
                } else {
                    seen.insert(&f.ops[v], v);
                }
            }
            if same_as.is_empty() {
                break;
            }
            for (v, o) in same_as {
                f.ops[v] = Op::Copy(o);
            }
            changed = true;
            f.resolve();
        }
        changed
    }

    fn step(&self, f: &mut Fun, m: &[u32], v: V) -> Option<(&'static str, Op)> {
        use Bin::*;
        let g = |v: V| m.get(v).copied().unwrap_or(!0);
        let op = f.ops[v].clone();
        // Constants to the right.
        if let Op::Bin(o @ (Add | Mul | And | Or | Xor), a, b) = op
            && (f.konst(a).is_some() && f.konst(b).is_none())
        {
            return Some(("constant on the right", Op::Bin(o, b, a)));
        }
        match op {
            Op::Not(a) => {
                if let Some(c) = f.konst(a) {
                    return Some(("fold", Op::Const(!c)));
                }
                if let Op::Not(x) = f.ops[a] {
                    return Some(("double not", Op::Copy(x)));
                }
            }
            Op::Neg(a) => {
                if let Some(c) = f.konst(a) {
                    return Some(("fold", Op::Const(c.wrapping_neg())));
                }
            }
            Op::LNot(a) => match f.ops[a].clone() {
                Op::Const(c) => return Some(("fold", Op::Const((c == 0) as u32))),
                Op::LNot(x) => return Some(("double not", Op::Copy(x))),
                Op::Rel(r, x, y) => {
                    return Some((
                        "not of a comparison",
                        match r {
                            Rel::Eq => Op::Rel(Rel::Ne, x, y),
                            Rel::Ne => Op::Rel(Rel::Eq, x, y),
                            Rel::Ult => Op::Rel(Rel::Ule, y, x),
                            Rel::Ule => Op::Rel(Rel::Ult, y, x),
                            Rel::Slt => Op::Rel(Rel::Sle, y, x),
                            Rel::Sle => Op::Rel(Rel::Slt, y, x),
                        },
                    ));
                }
                Op::Bin(o @ (And | Or), x, y) if is_bool(f, x) && is_bool(f, y) => {
                    let (x, y) = (f.add(Op::LNot(x)), f.add(Op::LNot(y)));
                    return Some((
                        "not of and/or",
                        Op::Bin(if o == And { Or } else { And }, x, y),
                    ));
                }
                Op::Bits { n: 1, .. } => {
                    let z = f.add(Op::Const(0));
                    return Some(("not of a bit", Op::Rel(Rel::Eq, a, z)));
                }
                _ => {}
            },
            Op::Sel(c, a, b) => {
                if let Some(k) = f.konst(c) {
                    return Some(("fold", Op::Copy(if k != 0 { a } else { b })));
                }
                if a == b {
                    return Some(("same either way", Op::Copy(a)));
                }
                match (f.konst(a), f.konst(b)) {
                    (Some(1), Some(0)) if is_bool(f, c) => {
                        return Some(("a truth value", Op::Copy(c)));
                    }
                    (Some(0), Some(1)) if is_bool(f, c) => {
                        return Some(("a truth value", Op::LNot(c)));
                    }
                    _ => {}
                }
            }
            Op::Carry(a, b, c) => match f.konst(c) {
                // a - y - 0: the carry says there was no borrow.
                Some(1) => {
                    let y = self.unnot(f, b);
                    return Some(("compare", Op::Rel(Rel::Ule, y, a)));
                }
                Some(0) => {
                    if f.konst(b) == Some(0) {
                        return Some(("fold", Op::Const(0)));
                    }
                    let s = f.add(Op::Bin(Add, a, b));
                    return Some(("carry of an add", Op::Rel(Rel::Ult, s, a)));
                }
                _ => {}
            },
            Op::Over(_a, b, c) => {
                if f.konst(c) == Some(1) {
                    let y = self.unnot(f, b);
                    if f.konst(y) == Some(0) {
                        return Some(("fold", Op::Const(0)));
                    }
                }
                if f.konst(c) == Some(0) && f.konst(b) == Some(0) {
                    return Some(("fold", Op::Const(0)));
                }
            }
            Op::ShCarry {
                kind, v: x, amt, ..
            } => {
                if let Some(c) = f.konst(amt).filter(|c| (1..32).contains(c)) {
                    let lo = if kind == 0 { 32 - c } else { c - 1 };
                    return Some((
                        "carry of a shift",
                        Op::Bits {
                            v: x,
                            lo: lo as u8,
                            n: 1,
                            signed: false,
                        },
                    ));
                }
            }
            Op::Bits {
                v: x,
                lo,
                n,
                signed,
            } => return self.bits(f, m, x, lo, n, signed),
            Op::Rel(r, a, b) => return self.rel(f, m, r, a, b),
            Op::Load(w, a) => {
                // A constant ROM word the code reads is a constant.
                if let Some(c) = f.konst(a)
                    && (0x0800_0000..0x0a00_0000).contains(&c)
                    && c % 4 == 0
                    && self.w.ctx.disc.data.iter().any(|&(s, e)| s <= c && c < e)
                    && w == W::W
                    && let Some(x) = self.w.word(c)
                {
                    return Some(("literal pool", Op::Const(x)));
                }
            }
            Op::Call(To::Ptr(p), ref args) => {
                // One that isn't called as C calls is when it is built again
                // ([`crate::value::Seen`]).
                if let Some(k) = f.konst(p)
                    && let Some(s) = self.w.sigs.get(&k)
                    && crate::odd::plain(s)
                    && s.gives == [At::Reg(0)]
                    && s.params.len() <= args.len()
                {
                    let n = s.params.len();
                    return Some((
                        "call of a known function",
                        Op::Call(To::Fn(k), args[..n].to_vec()),
                    ));
                }
            }
            Op::Bin(o, a, b) => return self.bin(f, m, o, a, b),
            _ => {}
        }
        let _ = g;
        None
    }

    fn unnot(&self, f: &mut Fun, b: V) -> V {
        match f.ops[b] {
            Op::Not(y) => y,
            Op::Const(c) => f.add(Op::Const(!c)),
            _ => f.add(Op::Not(b)),
        }
    }

    fn bits(
        &self,
        f: &mut Fun,
        m: &[u32],
        x: V,
        lo: u8,
        n: u8,
        signed: bool,
    ) -> Option<(&'static str, Op)> {
        use Bin::*;
        let g = |v: V| m.get(v).copied().unwrap_or(!0);
        if let Some(c) = f.konst(x) {
            let b = c >> lo & mask(n);
            let b = if signed && b >> (n - 1) & 1 != 0 {
                b | !mask(n)
            } else {
                b
            };
            return Some(("fold", Op::Const(b)));
        }
        if lo == 0 && n == 32 {
            return Some(("whole word", Op::Copy(x)));
        }
        if lo == 0 && !signed && g(x) & !mask(n) == 0 {
            return Some(("already that narrow", Op::Copy(x)));
        }
        if lo == 0 && signed && fits_signed(f, m, x, n, &mut vec![]) {
            return Some(("already that narrow", Op::Copy(x)));
        }
        if signed && (g(x) >> lo) >> (n - 1) & 1 == 0 && lo as u32 + n as u32 == 32 {
            return Some((
                "never negative",
                Op::Bits {
                    v: x,
                    lo,
                    n,
                    signed: false,
                },
            ));
        }
        if n == 1 && !signed && lo == 31 {
            let z = f.add(Op::Const(0));
            return Some(("sign bit", Op::Rel(Rel::Slt, x, z)));
        }
        match f.ops[x].clone() {
            Op::Bits {
                v: y,
                lo: l2,
                n: n2,
                signed: s2,
            } => {
                if lo + n <= n2 {
                    return Some((
                        "bits of bits",
                        Op::Bits {
                            v: y,
                            lo: l2 + lo,
                            n,
                            signed,
                        },
                    ));
                }
                if !s2 && !signed && lo < n2 {
                    return Some((
                        "bits of bits",
                        Op::Bits {
                            v: y,
                            lo: l2 + lo,
                            n: n2 - lo,
                            signed,
                        },
                    ));
                }
            }
            Op::Bin(Shl, y, k) => {
                if let Some(k) = f.konst(k).filter(|&k| k < 32) {
                    let k = k as u8;
                    if lo >= k {
                        return Some((
                            "bits of a shift",
                            Op::Bits {
                                v: y,
                                lo: lo - k,
                                n,
                                signed,
                            },
                        ));
                    }
                }
            }
            Op::Bin(Shr, y, k) => {
                if let Some(k) = f.konst(k).filter(|&k| k as u8 + lo + n <= 32) {
                    return Some((
                        "bits of a shift",
                        Op::Bits {
                            v: y,
                            lo: lo + k as u8,
                            n,
                            signed,
                        },
                    ));
                }
            }
            // What one of two has nothing of there.
            Op::Bin(Or | Xor, a, b) if g(b) >> lo & mask(n) == 0 || g(a) >> lo & mask(n) == 0 => {
                let v = if g(b) >> lo & mask(n) == 0 { a } else { b };
                let v = Op::Bits { v, lo, n, signed };
                return Some(("bits of one side", v));
            }
            // What only the low bits of a sum need.
            Op::Bin(o @ (Add | Sub | Mul | And | Or | Xor), a, b)
                if lo == 0 || matches!(o, And | Or | Xor) =>
            {
                let top = lo + n;
                let (a2, b2) = (self.low(f, m, a, top), self.low(f, m, b, top));
                if (a2, b2) != (a, b) {
                    let y = f.add(Op::Bin(o, a2, b2));
                    return Some((
                        "only the low bits matter",
                        Op::Bits {
                            v: y,
                            lo,
                            n,
                            signed,
                        },
                    ));
                }
                // `x + 0xff` of which only 8 bits matter is `x - 1`.
                if let Some(c) = f.konst(b).filter(|_| o == Add) {
                    let c2 = (((c & mask(top)) << (32 - top)) as i32 >> (32 - top)) as u32;
                    if c2 != c {
                        let k = f.add(Op::Const(c2));
                        let y = f.add(Op::Bin(Add, a, k));
                        return Some((
                            "small constant",
                            Op::Bits {
                                v: y,
                                lo,
                                n,
                                signed,
                            },
                        ));
                    }
                }
                if let Some(c) = f.konst(b).filter(|_| matches!(o, And))
                    && c >> lo & mask(n) == mask(n)
                {
                    return Some((
                        "mask with no effect",
                        Op::Bits {
                            v: a,
                            lo,
                            n,
                            signed,
                        },
                    ));
                }
                if let Some(c) = f.konst(b).filter(|_| matches!(o, Or | Xor))
                    && c >> lo & mask(n) == 0
                {
                    return Some((
                        "bits it doesn't touch",
                        Op::Bits {
                            v: a,
                            lo,
                            n,
                            signed,
                        },
                    ));
                }
            }
            // ((y << k) + C) >> k is y + (C >> k).
            Op::Bin(Add | Sub, _, _) if lo > 0 => {
                if let Some(y) = self.unshift(f, x, lo) {
                    return Some((
                        "sum of shifted values",
                        Op::Bits {
                            v: y,
                            lo: 0,
                            n,
                            signed,
                        },
                    ));
                }
            }
            Op::Sel(c, a, b) if f.konst(a).is_some() && f.konst(b).is_some() => {
                let a = f.add(Op::Bits {
                    v: a,
                    lo,
                    n,
                    signed,
                });
                let b = f.add(Op::Bits {
                    v: b,
                    lo,
                    n,
                    signed,
                });
                return Some(("bits of a choice", Op::Sel(c, a, b)));
            }
            _ => {}
        }
        None
    }

    /// `x` as something shifted left by `k`, before the shift.
    fn unshift(&self, f: &mut Fun, x: V, k: u8) -> Option<V> {
        match f.ops[x].clone() {
            Op::Const(c) if c & mask(k) == 0 => Some(f.add(Op::Const(((c as i32) >> k) as u32))),
            Op::Bin(Bin::Shl, y, s) => {
                let s = f.konst(s)?;
                if s == k as u32 {
                    Some(y)
                } else if s > k as u32 && s < 32 {
                    let d = f.add(Op::Const(s - k as u32));
                    Some(f.add(Op::Bin(Bin::Shl, y, d)))
                } else {
                    None
                }
            }
            Op::Bin(o @ (Bin::Add | Bin::Sub), a, b) => {
                let a = self.unshift(f, a, k)?;
                let b = self.unshift(f, b, k)?;
                Some(f.add(Op::Bin(o, a, b)))
            }
            _ => None,
        }
    }

    /// `x` without the extensions that change only bits at `top` and up.
    fn low(&self, f: &mut Fun, m: &[u32], x: V, top: u8) -> V {
        let none = |v: V| m.get(v).is_some_and(|m| m & mask(top) == 0);
        match f.ops[x] {
            Op::Bits { v, lo: 0, n, .. } if n >= top => v,
            Op::Bin(Bin::And, v, c) if f.konst(c).is_some_and(|c| c & mask(top) == mask(top)) => v,
            Op::Bin(Bin::Or | Bin::Xor, v, y) if none(y) => v,
            Op::Bin(Bin::Or | Bin::Xor, y, v) if none(y) => v,
            _ => x,
        }
    }

    fn rel(&self, f: &mut Fun, m: &[u32], r: Rel, a: V, b: V) -> Option<(&'static str, Op)> {
        use Bin::*;
        let g = |v: V| m.get(v).copied().unwrap_or(!0);
        if let (Some(x), Some(y)) = (f.konst(a), f.konst(b)) {
            return Some(("fold", Op::Const(eval_rel(r, x, y) as u32)));
        }
        if a == b {
            return Some((
                "fold",
                Op::Const(matches!(r, Rel::Eq | Rel::Ule | Rel::Sle) as u32),
            ));
        }
        let kb = f.konst(b);
        let ka = f.konst(a);
        if matches!(r, Rel::Eq | Rel::Ne) && ka.is_some() {
            return Some(("constant on the right", Op::Rel(r, b, a)));
        }
        // Comparisons with a constant in one form: `<` below, `<=` above
        // turned to match C's usual `x > c` / `x < c`.
        if let (Rel::Ule | Rel::Sle, Some(c)) = (r, ka) {
            // c <= x is c-1 < x.
            let ok = if r == Rel::Ule {
                c != 0
            } else {
                c != 0x8000_0000
            };
            if ok {
                let k = f.add(Op::Const(c.wrapping_sub(1)));
                return Some((
                    "compare in one form",
                    Op::Rel(if r == Rel::Ule { Rel::Ult } else { Rel::Slt }, k, b),
                ));
            }
            return Some(("fold", Op::Const(1)));
        }
        match (r, kb) {
            (Rel::Ule, Some(0)) => return Some(("unsigned at zero", Op::Rel(Rel::Eq, a, b))),
            (Rel::Ult, Some(0)) => return Some(("fold", Op::Const(0))),
            (Rel::Ult, Some(1)) => {
                let z = f.add(Op::Const(0));
                return Some(("unsigned at zero", Op::Rel(Rel::Eq, a, z)));
            }
            (Rel::Ult, _) if ka == Some(0) => {
                return Some(("unsigned at zero", Op::Rel(Rel::Ne, b, a)));
            }
            _ => {}
        }
        // A bound past what the value can be.
        if let Some(c) = kb {
            let top = g(a);
            let nonneg = top >> 31 == 0;
            let max = if top == 0 {
                0
            } else {
                !0u32 >> top.leading_zeros()
            };
            match r {
                Rel::Eq if c & !top != 0 => return Some(("can't be equal", Op::Const(0))),
                Rel::Ne if c & !top != 0 => return Some(("can't be equal", Op::Const(1))),
                Rel::Slt if nonneg && c as i32 <= 0 => {
                    return Some(("never negative", Op::Const(0)));
                }
                Rel::Ule if max <= c => return Some(("always in range", Op::Const(1))),
                Rel::Ult if max < c => return Some(("always in range", Op::Const(1))),
                _ => {}
            }
            if is_bool(f, a) || g(a) == 1 && matches!(f.ops[a], Op::Phi(_)) && false {
                match (r, c) {
                    (Rel::Ne, 0) | (Rel::Eq, 1) => return Some(("a truth value", Op::Copy(a))),
                    (Rel::Eq, 0) | (Rel::Ne, 1) => return Some(("a truth value", Op::LNot(a))),
                    _ => {}
                }
            }
        }
        if matches!(r, Rel::Slt | Rel::Sle) && g(a) >> 31 == 0 && g(b) >> 31 == 0 {
            return Some((
                "never negative",
                Op::Rel(if r == Rel::Slt { Rel::Ult } else { Rel::Ule }, a, b),
            ));
        }
        let c = kb;
        match f.ops[a].clone() {
            Op::Bin(Sub, x, y) if c == Some(0) && matches!(r, Rel::Eq | Rel::Ne) => {
                return Some(("compare", Op::Rel(r, x, y)));
            }
            Op::Bin(Add, x, y)
                if matches!(r, Rel::Eq | Rel::Ne) && f.konst(y).is_some() && c.is_some() =>
            {
                let k = f.add(Op::Const(c.unwrap().wrapping_sub(f.konst(y).unwrap())));
                return Some(("compare", Op::Rel(r, x, k)));
            }
            Op::Bin(Xor, x, y) if c == Some(0) && matches!(r, Rel::Eq | Rel::Ne) => {
                return Some(("compare", Op::Rel(r, x, y)));
            }
            Op::Neg(x) if c == Some(0) && matches!(r, Rel::Eq | Rel::Ne) => {
                return Some(("compare", Op::Rel(r, x, b)));
            }
            // (x | -x) and its sign: x != 0.
            Op::Bin(Or, x, y) if r == Rel::Slt && c == Some(0) => {
                let neg = |a: V, b: V| {
                    matches!(f.ops[a], Op::Neg(z) if z == b)
                        || matches!(f.ops[a], Op::Bin(Sub, z, w) if w == b && f.konst(z) == Some(0))
                };
                if neg(x, y) {
                    return Some(("x | -x", Op::Rel(Rel::Ne, y, b)));
                }
                if neg(y, x) {
                    return Some(("x | -x", Op::Rel(Rel::Ne, x, b)));
                }
            }
            Op::Bin(Shl, x, k) => {
                if let Some(k) = f.konst(k).filter(|k| (1..32).contains(k)) {
                    let n = 32 - k as u8;
                    let signed = matches!(r, Rel::Slt | Rel::Sle);
                    let other = match (c, f.ops[b].clone()) {
                        (Some(c), _) if c & mask(k as u8) == 0 => {
                            Some(f.add(Op::Const(if signed {
                                ((c as i32) >> k) as u32
                            } else {
                                c >> k
                            })))
                        }
                        (_, Op::Bin(Shl, y, k2)) if f.konst(k2) == Some(k) => {
                            Some(f.add(Op::Bits {
                                v: y,
                                lo: 0,
                                n,
                                signed,
                            }))
                        }
                        _ => None,
                    };
                    if let Some(o) = other {
                        let x = f.add(Op::Bits {
                            v: x,
                            lo: 0,
                            n,
                            signed,
                        });
                        return Some(("compare of shifted values", Op::Rel(r, x, o)));
                    }
                }
            }
            Op::Bin(Add | Sub, ..) if matches!(r, Rel::Ult | Rel::Ule) && c.is_some() => {
                // ((x << 24) + C) compared with D: 8-bit arithmetic.
                let c = c.unwrap();
                for k in [24u8, 16] {
                    // `<= 0x00ffffff`-style bounds round down.
                    let low = c & mask(k);
                    if (low == 0 && r == Rel::Ult || low == 0 || low == mask(k) && r == Rel::Ule)
                        && let Some(y) = self.unshift(f, a, k)
                        && !matches!(f.ops[a], Op::Const(_))
                        && shifted(f, a, k)
                    {
                        let x = f.add(Op::Bits {
                            v: y,
                            lo: 0,
                            n: 32 - k,
                            signed: false,
                        });
                        let d = f.add(Op::Const(c >> k));
                        return Some(("compare of shifted values", Op::Rel(r, x, d)));
                    }
                }
            }
            _ => {}
        }
        // The same with the constant on the left.
        if let (Some(c), Op::Bin(Shl | Add, ..)) = (ka, f.ops[b].clone()) {
            for k in [24u8, 16] {
                let signed = matches!(r, Rel::Slt | Rel::Sle);
                let low = c & mask(k);
                if (low == 0 || low == mask(k) && matches!(r, Rel::Ult | Rel::Slt))
                    && shifted(f, b, k)
                {
                    let Some(y) = self.unshift(f, b, k) else {
                        continue;
                    };
                    let x = f.add(Op::Bits {
                        v: y,
                        lo: 0,
                        n: 32 - k,
                        signed,
                    });
                    let d = f.add(Op::Const(if signed {
                        ((c as i32) >> k) as u32
                    } else {
                        c >> k
                    }));
                    return Some(("compare of shifted values", Op::Rel(r, d, x)));
                }
            }
        }
        None
    }

    fn bin(&self, f: &mut Fun, m: &[u32], o: Bin, a: V, b: V) -> Option<(&'static str, Op)> {
        use Bin::*;
        let g = |v: V| m.get(v).copied().unwrap_or(!0);
        let (ka, kb) = (f.konst(a), f.konst(b));
        if let (Some(x), Some(y)) = (ka, kb)
            && let Some(z) = eval_bin(o, x, y)
        {
            return Some(("fold", Op::Const(z)));
        }
        let fc = |f: &mut Fun, c: u32| f.add(Op::Const(c));
        match (o, kb) {
            (Add | Sub | Or | Xor | Shl | Shr | Sar | Ror, Some(0)) => {
                return Some(("no effect", Op::Copy(a)));
            }
            (And | Mul, Some(0)) => return Some(("fold", Op::Const(0))),
            (And, Some(c)) if g(a) & !c == 0 => return Some(("mask with no effect", Op::Copy(a))),
            (Mul | SDiv | UDiv, Some(1)) => return Some(("no effect", Op::Copy(a))),
            (Shl | Shr, Some(c)) if c & 0xff >= 32 => return Some(("fold", Op::Const(0))),
            (Sub, Some(c)) => {
                let k = fc(f, c.wrapping_neg());
                return Some(("subtract a constant", Op::Bin(Add, a, k)));
            }
            (Or, Some(u32::MAX)) => return Some(("fold", Op::Const(!0))),
            (Xor, Some(u32::MAX)) => return Some(("not", Op::Not(a))),
            _ => {}
        }
        if a == b {
            match o {
                And | Or => return Some(("no effect", Op::Copy(a))),
                Sub | Xor => return Some(("fold", Op::Const(0))),
                Add => {
                    let k = fc(f, 1);
                    return Some(("doubling", Op::Bin(Shl, a, k)));
                }
                _ => {}
            }
        }
        match (o, f.ops[a].clone(), f.ops[b].clone()) {
            (Add, Op::Sp(x), Op::Const(c)) => return Some(("stack address", Op::Sp(x + c as i32))),
            (Add | Or | Xor | And, Op::Bin(o2, x, k), Op::Const(c))
                if o2 == o && f.konst(k).is_some() =>
            {
                if let Some(k) = f.konst(k) {
                    let k = fc(f, eval_bin(o, k, c).unwrap());
                    return Some(("constants together", Op::Bin(o, x, k)));
                }
            }
            // An array on the stack: its start is the constant's.
            (Add, Op::Bin(Add, x, y), Op::Const(c))
                if matches!(f.ops[x], Op::Sp(_)) || matches!(f.ops[y], Op::Sp(_)) =>
            {
                let (s, i) = if matches!(f.ops[x], Op::Sp(_)) {
                    (x, y)
                } else {
                    (y, x)
                };
                let Op::Sp(o) = f.ops[s] else { unreachable!() };
                let c = c as i32;
                // Not out of the local it is in, once those are known.
                let hit = |b: &Obj, o| (b.off..b.off + b.size as i32).contains(&o);
                if f.objs.iter().any(|b| hit(b, o) && !hit(b, o + c)) {
                    return None;
                }
                let s = f.add(Op::Sp(o + c));
                return Some(("stack address", Op::Bin(Add, s, i)));
            }
            // (x + c) + y: constants outside, so an address ends in them.
            (Add, Op::Bin(Add, x, k), y) if f.konst(k).is_some() && !matches!(y, Op::Const(_)) => {
                let s = f.add(Op::Bin(Add, x, b));
                return Some(("constant outside", Op::Bin(Add, s, k)));
            }
            (Add, _, Op::Bin(Add, x, k)) if f.konst(k).is_some() => {
                let s = f.add(Op::Bin(Add, a, x));
                return Some(("constant outside", Op::Bin(Add, s, k)));
            }
            (Sub, Op::Const(0), _) => return Some(("negate", Op::Neg(b))),
            (Add, x, Op::Not(y)) if !matches!(x, Op::Const(_)) => {
                let s = f.add(Op::Bin(Sub, a, y));
                let k = fc(f, !0);
                return Some(("subtract", Op::Bin(Add, s, k)));
            }
            (Add, Op::Not(y), Op::Const(c)) => {
                let k = fc(f, c.wrapping_sub(1));
                return Some(("subtract", Op::Bin(Sub, k, y)));
            }
            (Add, Op::Bin(Sub, x, y), Op::Const(c)) if f.konst(x).is_some() => {
                let k = fc(f, f.konst(x).unwrap().wrapping_add(c));
                return Some(("constants together", Op::Bin(Sub, k, y)));
            }
            (Add, _, Op::Neg(y)) => return Some(("subtract", Op::Bin(Sub, a, y))),
            (Add, Op::Neg(y), _) if kb.is_none() => return Some(("subtract", Op::Bin(Sub, b, y))),
            // Multiplications agbcc made of shifts and adds.
            (Shl, Op::Bin(Shl, x, k), Op::Const(c)) => {
                if let Some(k) = f.konst(k).filter(|k| k + c < 32) {
                    let k = fc(f, k + c);
                    return Some(("shifts together", Op::Bin(Shl, x, k)));
                }
            }
            (Shl, Op::Bin(Mul, x, k), Op::Const(c)) if f.konst(k).is_some() => {
                let k = fc(f, f.konst(k).unwrap() << c);
                return Some(("multiply by a constant", Op::Bin(Mul, x, k)));
            }
            (Mul, Op::Bin(Mul | Shl, x, k), Op::Const(c)) if f.konst(k).is_some() => {
                let k = f.konst(k).unwrap();
                let k = if matches!(f.ops[a], Op::Bin(Shl, ..)) {
                    1u32 << (k & 31)
                } else {
                    k
                };
                let k = fc(f, k.wrapping_mul(c));
                return Some(("multiply by a constant", Op::Bin(Mul, x, k)));
            }
            (Add | Sub, _, _) if kb.is_none() && ka.is_none() => {
                let (x, p) = times(f, a);
                let (y, q) = times(f, b);
                if x == y {
                    let k = if o == Add {
                        p.wrapping_add(q)
                    } else {
                        p.wrapping_sub(q)
                    };
                    let k = fc(f, k);
                    return Some(("multiply by a constant", Op::Bin(Mul, x, k)));
                }
                // `x * k - x` inside a longer sum: (y + x*p) - x.
            }
            (Shl, Op::Bin(Add, x, k), Op::Const(c)) if f.konst(k).is_some() => {
                let y = f.add(Op::Bin(Shl, x, b));
                let k = fc(f, f.konst(k).unwrap() << c);
                return Some(("constant outside", Op::Bin(Add, y, k)));
            }
            (Mul, Op::Bin(Add, x, k), Op::Const(c)) if f.konst(k).is_some() => {
                let y = f.add(Op::Bin(Mul, x, b));
                let k = fc(f, f.konst(k).unwrap().wrapping_mul(c));
                return Some(("constant outside", Op::Bin(Add, y, k)));
            }
            // Shift pairs are fields.
            (Shr | Sar, Op::Bin(Shl, x, k), Op::Const(c)) => {
                if let Some(k) = f.konst(k).filter(|&k| k > 0 && k < 32 && c < 32) {
                    let signed = o == Sar;
                    if c >= k {
                        return Some((
                            "shift pair",
                            Op::Bits {
                                v: x,
                                lo: (c - k) as u8,
                                n: (32 - c) as u8,
                                signed,
                            },
                        ));
                    }
                    let y = f.add(Op::Bits {
                        v: x,
                        lo: 0,
                        n: (32 - k) as u8,
                        signed,
                    });
                    let k = fc(f, k - c);
                    return Some(("shift pair", Op::Bin(Shl, y, k)));
                }
            }
            (Shr, _, Op::Const(c)) if (1..32).contains(&c) && shifted(f, a, 16) && c >= 16 => {
                return Some((
                    "shift pair",
                    Op::Bits {
                        v: a,
                        lo: c as u8,
                        n: (32 - c) as u8,
                        signed: false,
                    },
                ));
            }
            (Sar, _, Op::Const(c)) if (1..32).contains(&c) && shifted(f, a, 16) && c >= 16 => {
                return Some((
                    "shift pair",
                    Op::Bits {
                        v: a,
                        lo: c as u8,
                        n: (32 - c) as u8,
                        signed: true,
                    },
                ));
            }
            (
                Shr,
                Op::Bits {
                    v: x,
                    lo,
                    n,
                    signed: false,
                },
                Op::Const(c),
            ) if (c as u8) < n => {
                return Some((
                    "shift pair",
                    Op::Bits {
                        v: x,
                        lo: lo + c as u8,
                        n: n - c as u8,
                        signed: false,
                    },
                ));
            }
            (Sar, _, Op::Const(_)) if g(a) >> 31 == 0 && f.divided(a).is_none() => {
                return Some(("never negative", Op::Bin(Shr, a, b)));
            }
            // Signed division by a power of two rounds towards zero.
            (Sar, _, Op::Const(c)) if (1..31).contains(&c) => {
                if let Some(x) = f.rounded(a, mask(c as u8)) {
                    let k = fc(f, 1 << c);
                    return Some(("divide by a power of two", Op::Bin(SDiv, x, k)));
                }
            }
            (And, _, Op::Const(c)) if c.wrapping_add(1).is_power_of_two() && c != 0 => {
                let n = c.trailing_ones() as u8;
                match f.ops[a].clone() {
                    Op::Bin(Shr, x, k) if f.konst(k).is_some_and(|k| k as u8 + n <= 32) => {
                        let lo = f.konst(k).unwrap() as u8;
                        return Some((
                            "shift and mask",
                            Op::Bits {
                                v: x,
                                lo,
                                n,
                                signed: false,
                            },
                        ));
                    }
                    _ => {
                        return Some((
                            "low bits",
                            Op::Bits {
                                v: a,
                                lo: 0,
                                n,
                                signed: false,
                            },
                        ));
                    }
                }
            }
            (And, Op::Bits { v: x, lo: 0, n, .. }, Op::Const(c)) if c & !mask(n) == 0 => {
                return Some(("mask inside", Op::Bin(And, x, b)));
            }
            (Xor, x, Op::Const(1)) if is_bool(f, a) && !matches!(x, Op::Const(_)) => {
                return Some(("a truth value", Op::LNot(a)));
            }
            // `(x << 16) + 0x10000` is `(x + 1) << 16`.
            (Add, Op::Bin(Shl, x, k), Op::Const(c))
                if f.konst(k)
                    .is_some_and(|k| k > 7 && k < 32 && c & mask(k as u8) == 0) =>
            {
                let n = f.konst(k).unwrap();
                let c = fc(f, ((c as i32) >> n) as u32);
                let s = f.add(Op::Bin(Add, x, c));
                return Some(("add under the shift", Op::Bin(Shl, s, k)));
            }
            // Flags put back together: N xor V is less-than, and so on.
            (Xor, _, _) => {
                for (p, q) in [(a, b), (b, a)] {
                    if let (Op::Rel(Rel::Slt, d, z), Op::Over(x, ny, c)) =
                        (f.ops[p].clone(), f.ops[q].clone())
                        && f.konst(z) == Some(0)
                        && f.konst(c) == Some(1)
                    {
                        let y = self.unnot(f, ny);
                        let is_diff = match f.ops[d].clone() {
                            Op::Bin(Sub, x2, y2) => x2 == x && same(f, y2, y),
                            Op::Bin(Add, x2, k) => {
                                x2 == x
                                    && f.konst(y)
                                        .is_some_and(|y| f.konst(k) == Some(y.wrapping_neg()))
                            }
                            _ => false,
                        } || linear(f, &[(d, 1)]) == linear(f, &[(x, 1), (y, -1)]);
                        if is_diff {
                            return Some(("signed compare", Op::Rel(Rel::Slt, x, y)));
                        }
                        if let (Some(x), Op::Bin(Sub, p, q)) = (f.konst(x), f.ops[d].clone())
                            && f.konst(p) == Some(x)
                            && same(f, q, y)
                        {
                            return Some(("signed compare", Op::Rel(Rel::Slt, p, q)));
                        }
                    }
                }
                // `cmn x, y` is `x < -y`, where `-y` can be said.
                for (p, q) in [(a, b), (b, a)] {
                    if let (Op::Rel(Rel::Slt, d, z), Op::Over(x, y, c)) =
                        (f.ops[p].clone(), f.ops[q].clone())
                        && f.konst(z) == Some(0)
                        && f.konst(c) == Some(0)
                        && linear(f, &[(d, 1)]) == linear(f, &[(x, 1), (y, 1)])
                    {
                        for (x, y) in [(x, y), (y, x)] {
                            if fits_signed(f, m, y, 31, &mut vec![]) {
                                let y = f.add(Op::Neg(y));
                                return Some(("signed compare", Op::Rel(Rel::Slt, x, y)));
                            }
                        }
                    }
                }
                if let (Op::LNot(p), Op::LNot(q)) = (f.ops[a].clone(), f.ops[b].clone()) {
                    return Some(("double not", Op::Bin(Xor, p, q)));
                }
            }
            (Or, Op::Rel(r1, x, y), Op::Rel(r2, p, q)) => {
                for (r1, x, y, r2, p, q) in [(r1, x, y, r2, p, q), (r2, p, q, r1, x, y)] {
                    if r2 == Rel::Eq && both(f, x, y, p, q) {
                        match r1 {
                            Rel::Slt => return Some(("less or equal", Op::Rel(Rel::Sle, x, y))),
                            Rel::Ult => return Some(("less or equal", Op::Rel(Rel::Ule, x, y))),
                            _ => {}
                        }
                    }
                }
            }
            (And, Op::Rel(r1, x, y), Op::Rel(r2, p, q)) => {
                for (r1, x, y, r2, p, q) in [(r1, x, y, r2, p, q), (r2, p, q, r1, x, y)] {
                    if r2 == Rel::Ne && both(f, x, y, p, q) {
                        match r1 {
                            Rel::Sle => return Some(("less than", Op::Rel(Rel::Slt, x, y))),
                            Rel::Ule => return Some(("less than", Op::Rel(Rel::Ult, x, y))),
                            _ => {}
                        }
                    }
                    // `c < x` with `x != c+1` and the like fold on the
                    // constant: c1 < x && x != c1+1  =>  c1+1 < x.
                    if r2 == Rel::Ne
                        && let (Some(c), Some(d)) = (f.konst(x), f.konst(q))
                        && y == p
                        && d == c.wrapping_add(1)
                        && matches!(r1, Rel::Ult | Rel::Slt)
                    {
                        return Some(("less than", Op::Rel(r1, q, y)));
                    }
                }
            }
            _ => {}
        }
        // An or of bits that don't meet the and's mask: a field's update,
        // left for the types to name.
        None
    }

    /// Branches on constants, empty blocks and chains of blocks.
    fn control(&self, f: &mut Fun) -> bool {
        let mut changed = false;
        // libgcc's division is an operator.
        for b in 0..f.blocks.len() {
            for e in f.blocks[b].effs.clone() {
                if let Op::Call(To::Fn(k), a) = &f.ops[e]
                    && let Some(o) = self.w.division(*k)
                    && a.len() == 2
                {
                    f.ops[e] = Op::Bin(o, a[0], a[1]);
                    f.blocks[b].effs.retain(|&x| x != e);
                    *f.fired.entry("libgcc's division").or_default() += 1;
                    changed = true;
                }
            }
        }
        for b in 0..f.blocks.len() {
            if f.blocks[b].dead {
                continue;
            }
            match f.blocks[b].term.clone() {
                Term::Br(c, x, y) => {
                    let to = match f.ops[c].clone() {
                        Op::Const(k) => Some(if k != 0 { x } else { y }),
                        _ if x == y && f.blocks[x].phis.is_empty() => Some(x),
                        Op::LNot(a) => {
                            f.blocks[b].term = Term::Br(a, y, x);
                            changed = true;
                            None
                        }
                        _ => None,
                    };
                    if let Some(t) = to {
                        f.blocks[b].term = Term::Jump(t);
                        changed = true;
                    }
                }
                Term::Switch(v, cases, None) => {
                    if let Some(t) = self.table(f, v, &cases) {
                        f.blocks[b].term = t;
                        *f.fired.entry("jump table").or_default() += 1;
                        changed = true;
                    }
                }
                _ => {}
            }
        }
        if changed {
            f.clean();
        }
        // The range check before a switch: its way out is the default.
        let preds = f.preds();
        for b in f.live_blocks().collect::<Vec<_>>() {
            let Term::Br(c, x, y) = f.blocks[b].term.clone() else {
                continue;
            };
            for (sw, out, taken) in [(x, y, true), (y, x, false)] {
                let Term::Switch(v, cases, None) = f.blocks[sw].term.clone() else {
                    continue;
                };
                if preds[sw].len() != 1
                    || !f.blocks[sw].effs.is_empty()
                    || !f.blocks[sw].phis.is_empty()
                    || !cases.iter().all(|c| c.0 < 0x1000)
                {
                    continue;
                }
                // In range: v < n or v <= n, where the cases are 0..n.
                let n = cases.len() as u32;
                let bound = match (f.ops[c].clone(), taken) {
                    (Op::Rel(Rel::Ult, a, k), true) if a == v => f.konst(k),
                    (Op::Rel(Rel::Ule, a, k), true) if a == v => f.konst(k).map(|k| k + 1),
                    (Op::Rel(Rel::Ult, k, a), false) if a == v => f.konst(k).map(|k| k + 1),
                    (Op::Rel(Rel::Ule, k, a), false) if a == v => f.konst(k),
                    _ => None,
                };
                if bound != Some(n) {
                    continue;
                }
                // The targets' phis come from this block now.
                let ts: BTreeSet<usize> = cases.iter().map(|c| c.1).chain([out]).collect();
                if ts.iter().any(|&t| {
                    preds[t].contains(&b) && preds[t].contains(&sw) && !f.blocks[t].phis.is_empty()
                }) {
                    continue;
                }
                for &t in &ts {
                    for p in f.blocks[t].phis.clone() {
                        if let Op::Phi(a) = &mut f.ops[p] {
                            for x in a.iter_mut().filter(|x| x.0 == sw) {
                                x.0 = b;
                            }
                        }
                    }
                }
                f.blocks[b].term = Term::Switch(v, cases, Some(out));
                *f.fired.entry("switch's range check").or_default() += 1;
                f.clean();
                return true;
            }
        }
        // A block with one way in, from a block with one way out.
        for b in f.live_blocks().collect::<Vec<_>>() {
            if f.blocks[b].dead {
                continue;
            }
            while let Term::Jump(t) = f.blocks[b].term {
                let preds = f.preds();
                if t == b || preds[t].len() != 1 || !f.blocks[t].phis.is_empty() {
                    break;
                }
                let next = std::mem::replace(&mut f.blocks[t].term, Term::Stop);
                let effs = std::mem::take(&mut f.blocks[t].effs);
                for s in next.succs() {
                    for p in f.blocks[s].phis.clone() {
                        if let Op::Phi(a) = &mut f.ops[p] {
                            for x in a.iter_mut().filter(|x| x.0 == t) {
                                x.0 = b;
                            }
                        }
                    }
                }
                f.blocks[t].dead = true;
                f.blocks[b].effs.extend(effs);
                f.blocks[b].term = next;
                changed = true;
            }
        }
        // An empty block that only jumps on.
        for t in f.live_blocks().collect::<Vec<_>>() {
            let Term::Jump(s) = f.blocks[t].term else {
                continue;
            };
            if t == 0
                || s == t
                || f.blocks[t].dead
                || !f.blocks[t].effs.is_empty()
                || !f.blocks[t].phis.is_empty()
            {
                continue;
            }
            let preds = f.preds();
            // An edge can't be doubled where phis tell its ends apart.
            if !f.blocks[s].phis.is_empty() && preds[t].iter().any(|p| preds[s].contains(p)) {
                continue;
            }
            if preds[t].contains(&s) && preds[t].is_empty() {
                continue;
            }
            for p in f.blocks[s].phis.clone() {
                if let Op::Phi(a) = &mut f.ops[p] {
                    let Some(i) = a.iter().position(|x| x.0 == t) else {
                        continue;
                    };
                    let v = a.remove(i).1;
                    for &q in &preds[t] {
                        if !a.contains(&(q, v)) {
                            a.push((q, v));
                        }
                    }
                }
            }
            for &p in &preds[t] {
                for x in f.blocks[p].term.succs_mut() {
                    if *x == t {
                        *x = s;
                    }
                }
            }
            f.blocks[t].dead = true;
            changed = true;
        }
        changed
    }

    /// A pointer that steps along beside a counter is the array indexed by
    /// the counter.
    pub fn induction(&self, f: &mut Fun) {
        let m = maybe_bits(f, &|f, v| self.w.narrow(f, v));
        let step = |f: &Fun, p: V| -> Option<(V, u32, u8, V, usize)> {
            // (start, step, width it wraps at, the next value, the latch)
            let Op::Phi(a) = &f.ops[p] else { return None };
            if a.len() != 2 {
                return None;
            }
            for (i, j) in [(0, 1), (1, 0)] {
                let next = a[j].1;
                let (sum, n) = match f.ops[next] {
                    Op::Bits {
                        v,
                        lo: 0,
                        n,
                        signed: false,
                    } => (v, n),
                    _ => (next, 32),
                };
                if let Op::Bin(Bin::Add, x, k) = f.ops[sum]
                    && x == p
                    && let Some(k) = f.konst(k)
                {
                    return Some((a[i].1, k, n, next, a[j].0));
                }
            }
            None
        };
        for b in f.live_blocks().collect::<Vec<_>>() {
            let phis = f.blocks[b].phis.clone();
            let steps: Vec<_> = phis
                .iter()
                .filter_map(|&p| Some((p, step(f, p)?)))
                .collect();
            let counter = steps.iter().find(|(i, (init, d, n, next, latch))| {
                let Some(c0) = f.konst(*init) else {
                    return false;
                };
                if !(1..=4).contains(d) || c0 > 0xffff {
                    return false;
                }
                // One that wraps before 32 bits: only where the loop goes on
                // below a bound it can't step over.
                *n == 32
                    || match f.blocks[*latch].term {
                        Term::Br(c, t, _) if t == b => match f.ops[c] {
                            Op::Rel(Rel::Ult | Rel::Ule | Rel::Slt | Rel::Sle, x, k) => {
                                x == *next
                                    && f.konst(k).is_some_and(|k| k as u64 + (*d as u64) < 1 << n)
                                    || x == *i
                                        && f.konst(k)
                                            .is_some_and(|k| k as u64 + 2 * (*d as u64) < 1 << n)
                            }
                            _ => false,
                        },
                        _ => false,
                    }
            });
            let Some(&(i, (i0, d, ..))) = counter else {
                continue;
            };
            let i0 = f.konst(i0).unwrap();
            for &(p, (p0, c, n, ..)) in &steps {
                // The start mustn't change in the loop: a constant, or a
                // value from before it (its own block isn't in the loop's).
                if p == i
                    || n != 32
                    || c % d != 0
                    || c as i32 <= 0
                    || (d != 1 && c < d)
                    || m[p] == 0
                {
                    continue;
                }
                if c == d && f.konst(p0).is_some_and(|c| c < 0x10000) {
                    continue;
                }
                let k = f.add(Op::Const(c / d));
                let x = f.add(Op::Bin(Bin::Mul, i, k));
                let s = f.add(Op::Bin(Bin::Add, x, p0));
                let z = f.add(Op::Const(i0.wrapping_mul(c / d).wrapping_neg()));
                f.ops[p] = Op::Bin(Bin::Add, s, z);
                f.blocks[b].phis.retain(|&q| q != p);
                *f.fired.entry("stepped pointer is an index").or_default() += 1;
            }
        }
        self.run(f);
    }

    /// A jump through a table: the index and each case's block.
    fn table(&self, f: &Fun, v: V, cases: &[(u32, usize)]) -> Option<Term> {
        // The Thumb bit, which `mov pc` has no use for.
        let v = match f.ops[v] {
            Op::Bin(Bin::Or, x, one) if f.konst(one) == Some(1) => x,
            _ => v,
        };
        let Op::Load(W::W, addr) = f.ops[v] else {
            return None;
        };
        let Op::Bin(Bin::Add, x, base) = f.ops[addr] else {
            return None;
        };
        let (Op::Bin(Bin::Shl, i, k), Some(base)) = (f.ops[x].clone(), f.konst(base)) else {
            return None;
        };
        if f.konst(k) != Some(2) {
            return None;
        }
        let mut out: Vec<(u32, usize)> = Vec::new();
        for n in 0..1024 {
            let Some(t) = self.w.word(base + 4 * n) else {
                break;
            };
            // The base may be before the table: the first case isn't 0.
            let Some(c) = cases.iter().find(|c| c.0 & !1 == t & !1) else {
                match out.len() {
                    0 | 1 => {
                        out.clear();
                        continue;
                    }
                    _ => break,
                }
            };
            // The next thing after the table may look like a target; the
            // code's own blocks never do.
            if self.w.ctx.is_code(base + 4 * n) || self.w.ctx.is_code((base + 4 * n) | 1) {
                if out.len() > 1 {
                    break;
                }
                out.clear();
                continue;
            }
            out.push((n, c.1));
        }
        (!out.is_empty()).then_some(Term::Switch(i, out, None))
    }
}

fn shifted(f: &Fun, v: V, k: u8) -> bool {
    match f.ops[v] {
        Op::Bin(Bin::Shl, _, s) => f.konst(s).is_some_and(|s| s >= k as u32),
        Op::Bin(Bin::Add | Bin::Sub, a, b) => {
            let ok = |x: V| shifted(f, x, k) || f.konst(x).is_some_and(|c| c & mask(k) == 0);
            ok(a) && ok(b)
        }
        _ => false,
    }
}

fn same(f: &Fun, a: V, b: V) -> bool {
    a == b || f.konst(a).is_some() && f.konst(a) == f.konst(b)
}

fn both(f: &Fun, x: V, y: V, p: V, q: V) -> bool {
    same(f, x, p) && same(f, y, q) || same(f, x, q) && same(f, y, p) || {
        // The same difference, however it was added up.
        let (a, b) = (linear(f, &[(x, 1), (y, -1)]), linear(f, &[(p, 1), (q, -1)]));
        a == b || a == linear(f, &[(p, -1), (q, 1)])
    }
}

/// A sum as its terms and a constant.
fn linear(f: &Fun, of: &[(V, i32)]) -> (std::collections::BTreeMap<V, i32>, u32) {
    let mut t = std::collections::BTreeMap::new();
    let mut c = 0u32;
    let mut work: Vec<(V, i32, u32)> = of.iter().map(|&(v, k)| (v, k, 0)).collect();
    while let Some((v, k, d)) = work.pop() {
        match f.ops[v] {
            Op::Const(x) => c = c.wrapping_add(x.wrapping_mul(k as u32)),
            Op::Bin(Bin::Add, a, b) if d < 12 => work.extend([(a, k, d + 1), (b, k, d + 1)]),
            Op::Bin(Bin::Sub, a, b) if d < 12 => work.extend([(a, k, d + 1), (b, -k, d + 1)]),
            Op::Copy(a) if d < 12 => work.push((a, k, d + 1)),
            _ => *t.entry(v).or_insert(0) += k,
        }
    }
    t.retain(|_, k| *k != 0);
    (t, c)
}

/// `v` as a value times a constant.
fn times(f: &Fun, v: V) -> (V, u32) {
    match f.ops[v] {
        Op::Bin(Bin::Mul, x, k) if f.konst(k).is_some() => (x, f.konst(k).unwrap()),
        Op::Bin(Bin::Shl, x, k) if f.konst(k).is_some_and(|k| k < 32) => {
            (x, 1 << f.konst(k).unwrap())
        }
        _ => (v, 1),
    }
}

impl Fun {
    fn divided(&self, v: V) -> Option<V> {
        match self.ops[v] {
            Op::Phi(_) | Op::Sel(..) => Some(v),
            _ => None,
        }
    }

    /// `x`, where `v` is `x`, plus `m` if `x` is negative: what a signed
    /// division by `m + 1` shifts.
    pub fn rounded(&self, v: V, m: u32) -> Option<V> {
        let plus = |a: V, x: V| matches!(self.ops[a], Op::Bin(Bin::Add, y, k) if y == x && self.konst(k) == Some(m));
        match &self.ops[v] {
            Op::Phi(args) if args.len() == 2 => {
                for (i, j) in [(0, 1), (1, 0)] {
                    let (x, y) = (args[i].1, args[j].1);
                    if plus(y, x) {
                        // The test that chose: x < 0, somewhere before.
                        let ok = self.live_blocks().any(|b| match self.blocks[b].term {
                            Term::Br(c, ..) => {
                                matches!(self.ops[c], Op::Rel(Rel::Slt, a, z) if a == x && self.konst(z) == Some(0))
                                    || matches!(self.ops[c], Op::Rel(Rel::Sle, z, a) if a == x && self.konst(z) == Some(0))
                                    || matches!(self.ops[c], Op::Rel(Rel::Slt, z, a) if a == x && self.konst(z) == Some(!0))
                            }
                            _ => false,
                        } && (b == args[i].0 || b == args[j].0));
                        if ok {
                            return Some(x);
                        }
                    }
                }
                None
            }
            Op::Bin(Bin::Add, x, s) if m == 1 => {
                // x + (x < 0), as (x >>> 31) reads.
                matches!(self.ops[*s], Op::Rel(Rel::Slt, a, z) if a == *x && self.konst(z) == Some(0)).then_some(*x)
            }
            _ => None,
        }
    }
}

/// Phis that only have each other and one value from elsewhere are that
/// value, however many there are: where two loops share a block, or a loop
/// has two ways round, what neither changes has one in each.
fn one_value(f: &mut Fun) -> bool {
    let phis: Vec<V> = (f.live_blocks())
        .flat_map(|b| f.blocks[b].phis.clone())
        .filter(|&p| matches!(f.ops[p], Op::Phi(_)))
        .collect();
    // Nothing yet for a phi all of whose values are phis with nothing yet.
    let mut is: HashMap<V, Option<V>> = phis.iter().map(|&p| (p, None)).collect();
    loop {
        let mut again = false;
        for &p in &phis {
            let Op::Phi(args) = &f.ops[p] else { continue };
            let mut all = args.iter().filter_map(|a| match is.get(&a.1) {
                Some(&x) => x,
                None => Some(a.1),
            });
            let first = all.next();
            let now = match first {
                Some(x) if all.any(|y| !same(f, x, y)) => Some(p),
                x => x,
            };
            // Two that were found to differ stay so.
            if is[&p] != Some(p) && is[&p] != now {
                is.insert(p, now);
                again = true;
            }
        }
        if !again {
            break;
        }
    }
    let mut changed = false;
    for p in phis {
        if let Some(Some(x)) = is.get(&p).copied()
            && x != p
        {
            f.ops[p] = Op::Copy(x);
            *f.fired.entry("one value all ways round").or_default() += 1;
            changed = true;
        }
    }
    if changed {
        f.resolve();
    }
    changed
}
