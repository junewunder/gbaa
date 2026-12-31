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
                match (num(w[0]), w.len() >= 3) {
                    (Ok(o), true) => d.structs.get_mut(s).unwrap().1.push((o as u32, w[1..w.len() - 1].join(" "), w[w.len() - 1].into())),
                    _ => bad.push(format!("field: {t}")),
                }
                continue;
            }
            open = None;
            if let Err(e) = d.line(&w, &mut open, find) {
                bad.push(format!("{t}: {e}"));
            }
        }
        (d, bad)
    }

    fn line(&mut self, w: &[&str], open: &mut Option<String>, find: &dyn Fn(&str) -> Option<u32>) -> Result<(), String> {
        let f = |i: usize| w.get(i).and_then(|n| find(n)).ok_or("no such function".to_string());
        let need = |n: usize| if w.len() < n { Err("too short".to_string()) } else { Ok(()) };
        let v = |i: usize| w[i].trim_start_matches(['v', 'b']).parse::<usize>().map_err(|_| format!("not a value: {}", w[i]));
        match w[0] {
            "struct" => {
                need(3)?;
                let n = w[1..w.len() - 1].join(" ");
                self.structs.insert(n.clone(), (num(w[w.len() - 1])? as u32, vec![]));
                *open = Some(n);
            }
            "global" => {
                need(4)?;
                self.globals.insert(num(w[1])? as u32, (w[2].into(), w[3..].join(" ")));
            }
            "param" => {
                need(5)?;
                self.params.insert((f(1)?, v(2)?), (w[3].into(), w[4..].join(" ")));
            }
            "ret" => {
                need(3)?;
                self.rets.insert(f(1)?, w[2..].join(" "));
            }
            "func" => {
                need(3)?;
                self.funcs.insert(f(1)?, w[2].into());
            }
            "local" => {
                need(5)?;
                self.locals.insert((f(1)?, num(w[2])? as i32), (num(w[3])? as u32, w[4..].join(" ")));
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
            let n: u32 = t[i..].split(['[', ']']).filter_map(|x| x.trim().parse::<u32>().ok()).product();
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
            let _ = writeln!(s, "0x{a:08x} = {{ name = \"{n}\", size = {}, type = \"{t}\" }}", self.size(t).unwrap_or(0));
        }
        for (n, (size, fs)) in &self.structs {
            let _ = writeln!(s, "[types.\"{n}\"]\nkind = \"struct\"\nsize = {size}\nfields = [");
            for (o, t, f) in fs {
                let _ = writeln!(s, "  {{ name = \"{f}\", off = {o}, size = {}, type = \"{t}\" }},", self.size(t).unwrap_or(4));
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
        to.rewrites.extend(self.rewrites.clone());
    }

    /// One fact a time, for a check of each: what it holds, by line.
    pub fn count(&self) -> usize {
        self.structs.len() + self.globals.len() + self.params.len() + self.rets.len() + self.funcs.len() + self.locals.len() + self.values.len() + self.names.len() + self.args.len() + self.splits.len() + self.rewrites.len()
    }
}
