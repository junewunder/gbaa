//! What an LLM (or a person) says about a program, as text: types, names
//! and edits, one a line. Kept, so that a rebuild asks nobody.

use crate::tree::Facts;
use std::collections::BTreeMap;
use std::fmt::Write;

#[derive(Clone, Debug, Default)]
pub struct Doc {
    /// By name: size, and each field's offset, type and name.
    pub structs: BTreeMap<String, (u32, Vec<(u32, String, String)>)>,
    pub globals: BTreeMap<u32, (String, String)>,
    pub params: BTreeMap<(u32, usize), (String, String)>,
    pub rets: BTreeMap<u32, String>,
    pub funcs: BTreeMap<u32, String>,
    pub locals: BTreeMap<(u32, i32), (u32, String)>,
    pub values: BTreeMap<(u32, usize), String>,
    pub names: BTreeMap<(u32, usize), String>,
    pub args: BTreeMap<(u32, u32), usize>,
    pub splits: BTreeMap<u32, Vec<usize>>,
    /// `rewrite F vN = op ..`: the text after the `=`.
    pub rewrites: BTreeMap<(u32, usize), String>,
    /// A function's result where an argument is this constant.
    pub cases: BTreeMap<(u32, usize, u32), String>,
}

fn num(s: &str) -> Result<i64, String> {
    let (neg, t) = match s.strip_prefix('-') {
        Some(t) => (true, t),
        None => (false, s),
    };
    let v = match t.strip_prefix("0x") {
        Some(h) => i64::from_str_radix(h, 16),
        None => t.parse(),
    }
    .map_err(|_| format!("not a number: {s}"))?;
    Ok(if neg { -v } else { v })
}

impl Doc {
    /// Reads facts; a line it can't read is an error by itself. `find`:
    /// a function by name or address.
    pub fn parse(text: &str, find: &dyn Fn(&str) -> Option<u32>) -> (Doc, Vec<String>) {
        let mut d = Doc::default();
        let mut bad = vec![];
        let mut open: Option<String> = None;
        for l in text.lines() {
            let l = l.split('#').next().unwrap();
            let t = l.trim();
            if t.is_empty() || t == "end" || t.starts_with("```") {
                open = open.filter(|_| t.is_empty());
                continue;
            }
            let w: Vec<&str> = t.split_whitespace().collect();
            if let (Some(s), true) = (&open, l.starts_with(char::is_whitespace)) {
                // `struct A *next` is a pointer too.
                let name = w[w.len() - 1].trim_start_matches('*');
                let stars = &w[w.len() - 1][..w[w.len() - 1].len() - name.len()];
                match (num(w[0]), w.len() >= 3) {
                    (Ok(o), true) => d.structs.get_mut(s).unwrap().1.push((
                        o as u32,
                        format!("{} {stars}", w[1..w.len() - 1].join(" "))
                            .trim_end()
                            .into(),
                        name.into(),
                    )),
                    _ => bad.push(format!("field: {t}")),
                }
                continue;
            }
            open = None;
            if let Err(e) = d.line(&w, &mut open, find) {
                bad.push(format!("{t}: {e}"));
            }
        }
        // A struct that holds itself has no size, and no reader of types
        // would come to its end.
        let names: Vec<String> = d.structs.keys().cloned().collect();
        for n in names {
            let fs = std::mem::take(&mut d.structs.get_mut(&n).unwrap().1);
            let (own, fs) = fs.into_iter().partition(|f| d.holds(&f.1, &n, 0));
            d.structs.get_mut(&n).unwrap().1 = fs;
            let own: Vec<(u32, String, String)> = own;
            bad.extend(own.iter().map(|f| format!("{n} holds itself: {}", f.2)));
        }
        (d, bad)
    }

    /// Whether a type has a struct in it (not behind a pointer).
    fn holds(&self, t: &str, n: &str, deep: u32) -> bool {
        let t = t.split('[').next().unwrap().trim();
        t == n
            || deep < 50
                && self
                    .structs
                    .get(t)
                    .is_some_and(|s| s.1.iter().any(|f| self.holds(&f.1, n, deep + 1)))
    }

    fn line(
        &mut self,
        w: &[&str],
        open: &mut Option<String>,
        find: &dyn Fn(&str) -> Option<u32>,
    ) -> Result<(), String> {
        let f = |i: usize| {
            w.get(i)
                .and_then(|n| find(n))
                .ok_or("no such function".to_string())
        };
        let need = |n: usize| {
            if w.len() < n {
                Err("too short".to_string())
            } else {
                Ok(())
            }
        };
        let v = |i: usize| {
            w[i].trim_start_matches(['v', 'b'])
                .parse::<usize>()
                .map_err(|_| format!("not a value: {}", w[i]))
        };
        match w[0] {
            "struct" => {
                need(3)?;
                let n = format!(
                    "struct {}",
                    w[1..w.len() - 1].join(" ").trim_start_matches("struct ")
                );
                self.structs
                    .insert(n.clone(), (num(w[w.len() - 1])? as u32, vec![]));
                *open = Some(n);
            }
            "global" => {
                need(4)?;
                self.globals
                    .insert(num(w[1])? as u32, (w[2].into(), w[3..].join(" ")));
            }
            "param" => {
                need(5)?;
                self.params
                    .insert((f(1)?, v(2)?), (w[3].into(), w[4..].join(" ")));
            }
            "ret" => {
                need(3)?;
                self.rets.insert(f(1)?, w[2..].join(" "));
            }
            // `case F ARG VALUE TYPE`
            "case" => {
                need(5)?;
                self.cases
                    .insert((f(1)?, v(2)?, num(w[3])? as u32), w[4..].join(" "));
            }
            "func" => {
                need(3)?;
                self.funcs.insert(f(1)?, w[2].into());
            }
            "local" => {
                need(5)?;
                self.locals.insert(
                    (f(1)?, num(w[2])? as i32),
                    (num(w[3])? as u32, w[4..].join(" ")),
                );
            }
            "value" => {
                need(4)?;
                self.values.insert((f(1)?, v(2)?), w[3..].join(" "));
            }
            "name" => {
                need(4)?;
                self.names.insert((f(1)?, v(2)?), w[3].into());
            }
            "args" => {
                need(4)?;
                self.args.insert((f(1)?, v(2)? as u32), num(w[3])? as usize);
            }
            "split" => {
                need(3)?;
                self.splits.entry(f(1)?).or_default().push(v(2)?);
            }
            "rewrite" => {
                need(5)?;
                self.rewrites.insert((f(1)?, v(2)?), w[4..].join(" "));
            }
            x => return Err(format!("no such fact: {x}")),
        }
        Ok(())
    }

    fn size(&self, t: &str) -> Option<u32> {
        let t = t.trim();
        if t.ends_with('*') || t.contains("(*)") {
            return Some(4);
        }
        if let Some(i) = t.find('[') {
            let n: u32 = t[i..]
                .split(['[', ']'])
                .filter_map(|x| x.trim().parse::<u32>().ok())
                .product();
            return Some(self.size(&t[..i])? * n);
        }
        Some(match t {
            "u8" | "s8" | "bool8" | "char" => 1,
            "u16" | "s16" | "bool16" => 2,
            "u32" | "s32" | "bool32" | "int" => 4,
            t => self.structs.get(t)?.0,
        })
    }

    /// The part of it a names file holds, as one.
    pub fn toml(&self, sha: &str) -> String {
        let mut s = format!("[map]\nrom_sha1 = \"{sha}\"\nformat = 1\n[data]\n");
        for (a, (n, t)) in &self.globals {
            let _ = writeln!(
                s,
                "0x{a:08x} = {{ name = \"{n}\", size = {}, type = \"{t}\" }}",
                self.size(t).unwrap_or(0)
            );
        }
        for (n, (size, fs)) in &self.structs {
            let _ = writeln!(
                s,
                "[types.\"{n}\"]\nkind = \"struct\"\nsize = {size}\nfields = ["
            );
            for (o, t, f) in fs {
                // `name:lo:n`: bits of the unit at `o`.
                if let [f, lo, n] = f.split(':').collect::<Vec<_>>()[..] {
                    let _ = writeln!(
                        s,
                        "  {{ name = \"{f}\", off = {o}, size = {}, type = \"{t}\", bits = [{lo}, {n}] }},",
                        self.size(t).unwrap_or(4)
                    );
                    continue;
                }
                let _ = writeln!(
                    s,
                    "  {{ name = \"{f}\", off = {o}, size = {}, type = \"{t}\" }},",
                    self.size(t).unwrap_or(4)
                );
            }
            s.push_str("]\n");
        }
        s
    }

    pub fn into_facts(&self, to: &mut Facts) {
        for (k, v) in &self.params {
            to.params.insert(*k, v.1.clone());
        }
        to.rets.extend(self.rets.clone());
        to.objs.extend(self.locals.clone());
        to.values.extend(self.values.clone());
        to.names.extend(self.names.clone());
        to.arity.extend(self.args.clone());
        to.splits.extend(self.splits.clone());
        to.cases.extend(self.cases.clone());
        to.rewrites.extend(self.rewrites.clone());
    }

    pub fn count(&self) -> usize {
        self.lines(&|_| String::new()).len()
    }

    /// Every fact by itself, as text.
    pub fn lines(&self, name: &dyn Fn(u32) -> String) -> Vec<String> {
        let mut o = vec![];
        for (n, (size, fs)) in &self.structs {
            let mut s = format!("struct {} {size}", n.trim_start_matches("struct "));
            for (off, t, f) in fs {
                let _ = write!(s, "\n  {off} {t} {f}");
            }
            o.push(s);
        }
        o.extend(
            self.globals
                .iter()
                .map(|(a, (n, t))| format!("global {a:#x} {n} {t}")),
        );
        o.extend(
            self.params
                .iter()
                .map(|((f, i), (n, t))| format!("param {} {i} {n} {t}", name(*f))),
        );
        o.extend(
            self.rets
                .iter()
                .map(|(f, t)| format!("ret {} {t}", name(*f))),
        );
        o.extend(
            self.funcs
                .iter()
                .map(|(f, n)| format!("func f_{f:08x} {n}")),
        );
        o.extend(
            self.locals
                .iter()
                .map(|((f, i), (n, t))| format!("local {} {i} {n} {t}", name(*f))),
        );
        o.extend(
            self.values
                .iter()
                .map(|((f, v), t)| format!("value {} v{v} {t}", name(*f))),
        );
        o.extend(
            self.names
                .iter()
                .map(|((f, v), t)| format!("name {} v{v} {t}", name(*f))),
        );
        o.extend(
            self.args
                .iter()
                .map(|((f, v), n)| format!("args {} v{v} {n}", name(*f))),
        );
        for (f, b) in &self.splits {
            o.extend(b.iter().map(|b| format!("split {} b{b}", name(*f))));
        }
        o.extend(
            self.cases
                .iter()
                .map(|((f, i, c), t)| format!("case {} {i} {c:#x} {t}", name(*f))),
        );
        o.extend(
            self.rewrites
                .iter()
                .map(|((f, v), t)| format!("rewrite {} v{v} = {t}", name(*f))),
        );
        o
    }

    /// The functions a fact is about.
    pub fn about(&self) -> std::collections::BTreeSet<u32> {
        let k = self
            .params
            .keys()
            .map(|k| k.0)
            .chain(self.rets.keys().copied())
            .chain(self.funcs.keys().copied());
        k.chain(self.locals.keys().map(|k| k.0))
            .chain(
                self.values
                    .keys()
                    .chain(self.names.keys())
                    .chain(self.rewrites.keys())
                    .map(|k| k.0),
            )
            .chain(self.args.keys().map(|k| k.0))
            .chain(self.splits.keys().copied())
            .chain(self.cases.keys().map(|k| k.0))
            .collect()
    }

    /// This, with what `o` says where this says nothing.
    pub fn over(mut self, o: &Doc) -> Doc {
        fn put<K: Ord + Clone, T: Clone>(a: &mut BTreeMap<K, T>, b: &BTreeMap<K, T>) {
            for (k, v) in b {
                a.entry(k.clone()).or_insert(v.clone());
            }
        }
        for (a, g) in &o.globals {
            // Not one inside a global this has.
            let inside = self
                .globals
                .range(..=*a)
                .next_back()
                .is_some_and(|(b, t)| a - b < self.size(&t.1).unwrap_or(1));
            if !inside {
                self.globals.insert(*a, g.clone());
            }
        }
        put(&mut self.structs, &o.structs);
        put(&mut self.params, &o.params);
        put(&mut self.rets, &o.rets);
        put(&mut self.funcs, &o.funcs);
        put(&mut self.locals, &o.locals);
        put(&mut self.values, &o.values);
        put(&mut self.names, &o.names);
        put(&mut self.args, &o.args);
        put(&mut self.splits, &o.splits);
        put(&mut self.cases, &o.cases);
        put(&mut self.rewrites, &o.rewrites);
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stars_and_structs_that_hold_themselves() {
        let (d, bad) = Doc::parse(
            "struct A 12\n  0 struct A *next\n  4 struct B b\n  8 struct A *[2] two\nstruct B 4\n  0 struct A a\n",
            &|_| None,
        );
        assert_eq!(d.structs["struct A"].1[0].1, "struct A *");
        assert_eq!(d.structs["struct A"].1[0].2, "next");
        assert_eq!(d.structs["struct A"].1.len(), 2);
        assert_eq!(d.structs["struct B"].1.len(), 1);
        assert_eq!(bad.len(), 1);
    }
}
