//! Edits of one function's values that someone asked for: a value put
//! another way, a block copied to each place that jumps to it.

use crate::tree::Facts;
use crate::value::{Bin, Fun, Op, Rel, Term, V, W};
use std::collections::BTreeMap;

pub fn apply(f: &mut Fun, facts: &Facts) -> Result<bool, String> {
    let mut any = false;
    for ((_, v), text) in facts.rewrites.range((f.key, 0)..=(f.key, V::MAX)) {
        if *v >= f.ops.len() || f.ops[*v].is_effect() {
            return Err(format!("rewrite of v{v}: not a pure value"));
        }
        let n = f.ops.len();
        let x = Text { f, s: text, at: 0 }.all()?;
        if reaches(f, x, *v) {
            f.ops.truncate(n);
            return Err(format!("rewrite of v{v} uses itself"));
        }
        for b in &mut f.blocks {
            b.phis.retain(|p| p != v);
        }
        f.ops[*v] = Op::Copy(x);
        any = true;
    }
    for &b in facts.splits.get(&f.key).into_iter().flatten() {
        split(f, b)?;
        any = true;
    }
    if any {
        f.clean();
    }
    Ok(any)
}

/// Whether computing `x` needs `v`, not through a phi or an effect.
fn reaches(f: &Fun, x: V, v: V) -> bool {
    let mut work = vec![x];
    let mut seen = vec![false; f.ops.len()];
    while let Some(x) = work.pop() {
        if x == v {
            return true;
        }
        if !std::mem::replace(&mut seen[x], true)
            && !f.ops[x].is_effect()
            && !matches!(f.ops[x], Op::Phi(_))
        {
            work.extend(f.ops[x].uses());
        }
    }
    false
}

/// `op a, b` with values, numbers, parameters' names or `(op ..)` inside.
struct Text<'a> {
    f: &'a mut Fun,
    s: &'a str,
    at: usize,
}

impl Text<'_> {
    fn word(&mut self) -> Option<String> {
        let rest = &self.s[self.at..];
        let t = rest.trim_start_matches([' ', ',', '\t']);
        self.at += rest.len() - t.len();
        let c = t.chars().next()?;
        let n = if "()[]".contains(c) {
            1
        } else {
            t.find([' ', ',', '(', ')', '[', ']', '\t'])
                .unwrap_or(t.len())
        };
        self.at += n;
        Some(t[..n].to_string())
    }
    fn all(mut self) -> Result<V, String> {
        let v = self.op()?;
        match self.word() {
            None => Ok(v),
            Some(w) => Err(format!("rewrite: `{w}` left over")),
        }
    }
    fn arg(&mut self) -> Result<V, String> {
        let w = self.word().ok_or("rewrite: an operand is missing")?;
        if w == "(" {
            let v = self.op()?;
            return match self.word().as_deref() {
                Some(")") => Ok(v),
                _ => Err("rewrite: `)` expected".into()),
            };
        }
        self.leaf(&w)
    }
    fn leaf(&mut self, w: &str) -> Result<V, String> {
        if let Some(n) = w.strip_prefix('v').and_then(|n| n.parse::<usize>().ok()) {
            return if n < self.f.ops.len() {
                Ok(n)
            } else {
                Err(format!("rewrite: no {w}"))
            };
        }
        if let Some(i) = self.f.sig.params.iter().position(|p| p.name == w) {
            return Ok(self.f.add(Op::Param(i)));
        }
        let (neg, t) = match w.strip_prefix('-') {
            Some(t) => (true, t),
            None => (false, w),
        };
        let c = match t.strip_prefix("0x") {
            Some(h) => u32::from_str_radix(h, 16),
            None => t.parse(),
        }
        .map_err(|_| format!("rewrite: `{w}`?"))?;
        Ok(self
            .f
            .add(Op::Const(if neg { c.wrapping_neg() } else { c })))
    }
    fn op(&mut self) -> Result<V, String> {
        let w = self.word().ok_or("rewrite: empty")?;
        if w == "(" {
            self.at -= 1;
            return self.arg();
        }
        let bin = [
            ("add", Bin::Add),
            ("sub", Bin::Sub),
            ("mul", Bin::Mul),
            ("and", Bin::And),
            ("or", Bin::Or),
            ("xor", Bin::Xor),
            ("shl", Bin::Shl),
            ("shr", Bin::Shr),
            ("sar", Bin::Sar),
            ("ror", Bin::Ror),
            ("sdiv", Bin::SDiv),
            ("udiv", Bin::UDiv),
            ("srem", Bin::SRem),
            ("urem", Bin::URem),
        ];
        let rel = [
            ("eq", Rel::Eq),
            ("ne", Rel::Ne),
            ("ult", Rel::Ult),
            ("ule", Rel::Ule),
            ("slt", Rel::Slt),
            ("sle", Rel::Sle),
        ];
        let op = if let Some(b) = bin.iter().find(|b| b.0 == w) {
            Op::Bin(b.1, self.arg()?, self.arg()?)
        } else if let Some(r) = rel.iter().find(|b| b.0 == w) {
            Op::Rel(r.1, self.arg()?, self.arg()?)
        } else {
            match w.as_str() {
                "not" => Op::Not(self.arg()?),
                "neg" => Op::Neg(self.arg()?),
                "lnot" => Op::LNot(self.arg()?),
                "select" => Op::Sel(self.arg()?, self.arg()?, self.arg()?),
                "ubits" | "sbits" => {
                    let v = self.arg()?;
                    let mut r = String::new();
                    while let Some(t) = self.word() {
                        if t == "]" {
                            break;
                        }
                        r.push_str(&t);
                    }
                    let (lo, hi) = r
                        .trim_start_matches('[')
                        .split_once("..")
                        .ok_or("rewrite: bits need [lo..hi]")?;
                    let (lo, hi): (u8, u8) = (
                        lo.parse().map_err(|_| "rewrite: bits")?,
                        hi.parse().map_err(|_| "rewrite: bits")?,
                    );
                    if lo >= hi || hi > 32 {
                        return Err("rewrite: bits".into());
                    }
                    Op::Bits {
                        v,
                        lo,
                        n: hi - lo,
                        signed: w == "sbits",
                    }
                }
                w => return self.leaf(w),
            }
        };
        let _ = W::B;
        Ok(self.f.add(op))
    }
}

/// A copy of block `b` for each block that jumps to it: refused where
/// something past `b` uses what it computes.
pub fn split(f: &mut Fun, b: usize) -> Result<(), String> {
    if b == 0 || b >= f.blocks.len() || f.blocks[b].dead {
        return Err(format!("split: no b{b}"));
    }
    let preds = f.preds()[b].clone();
    if preds.len() < 2 || preds.contains(&b) {
        return Err(format!("split: b{b} isn't a place several ways join"));
    }
    if f.blocks[b].effs.len() > 12 {
        return Err(format!("split: b{b} is too long to copy"));
    }
    // What depends on the block's own values.
    let mut own = vec![false; f.ops.len()];
    for &v in f.blocks[b].phis.iter().chain(&f.blocks[b].effs) {
        own[v] = true;
    }
    loop {
        let mut again = false;
        for v in 0..f.ops.len() {
            if !own[v]
                && !f.ops[v].is_effect()
                && !matches!(f.ops[v], Op::Phi(_))
                && f.ops[v].uses().iter().any(|&u| own[u])
            {
                own[v] = true;
                again = true;
            }
        }
        if !again {
            break;
        }
    }
    for c in f.live_blocks().filter(|&c| c != b) {
        let bl = &f.blocks[c];
        let uses = bl
            .effs
            .iter()
            .flat_map(|&e| f.ops[e].uses())
            .chain(bl.term.uses());
        let phis = bl.phis.iter().flat_map(|&p| match &f.ops[p] {
            Op::Phi(a) => a.iter().filter(|x| x.0 != b).map(|x| x.1).collect(),
            _ => vec![],
        });
        if uses.chain(phis).any(|u| own[u]) {
            return Err(format!("split: what b{b} computes is used in b{c}"));
        }
    }
    let list: Vec<V> = (0..own.len()).filter(|&v| own[v]).collect();
    let mut done = std::collections::BTreeSet::new();
    for &p in preds.iter().skip(1) {
        if !done.insert(p) {
            continue;
        }
        let map: BTreeMap<V, V> = list.iter().map(|&v| (v, f.add(f.ops[v].clone()))).collect();
        let nb = f.blocks.len();
        for (&v, &n) in &map {
            if let Op::Phi(a) = &f.ops[v] {
                let x = a
                    .iter()
                    .find(|x| x.0 == p)
                    .map(|x| x.1)
                    .ok_or("split: a phi lacks an edge")?;
                f.ops[n] = Op::Copy(x);
            } else {
                for u in f.ops[n].uses_mut() {
                    *u = map.get(u).copied().unwrap_or(*u);
                }
                if let Some(&at) = f.at.get(&v) {
                    f.at.insert(n, at);
                }
            }
        }
        let mut c = f.blocks[b].clone();
        c.phis.clear();
        for e in c.effs.iter_mut().chain(c.term.uses_mut()) {
            *e = map.get(e).copied().unwrap_or(*e);
        }
        for t in c.term.succs() {
            for q in f.blocks[t].phis.clone() {
                if let Op::Phi(a) = &mut f.ops[q]
                    && !a.iter().any(|x| x.0 == nb)
                    && let Some(v) = a.iter().find(|x| x.0 == b).map(|x| x.1)
                {
                    a.push((nb, map.get(&v).copied().unwrap_or(v)));
                }
            }
        }
        f.blocks.push(c);
        for s in f.blocks[p].term.succs_mut() {
            if *s == b {
                *s = nb;
            }
        }
        for &q in &f.blocks[b].phis {
            if let Op::Phi(a) = &mut f.ops[q] {
                a.retain(|x| x.0 != p);
            }
        }
    }
    let _ = Term::Stop;
    Ok(())
}
