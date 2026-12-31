//! A game, loaded: its code, its functions' blocks, names and signatures.

use crate::value::{Par, Sig};
use analysis::discovery::Discovery;
use codegen::func::{Ctx, Func, build_func};
use codegen::names::{Kind, SourceMap};
use codegen::saves::{Summaries, summarize};
use rayon::prelude::*;
use std::collections::BTreeMap;

pub struct World {
    pub rom: &'static [u8],
    pub ctx: &'static Ctx<'static>,
    pub names: &'static SourceMap,
    /// Every name the game has, for the command line only.
    pub alias: &'static SourceMap,
    pub base: &'static [String],
    pub fn_names: BTreeMap<u32, String>,
    pub funcs: &'static BTreeMap<u32, Func>,
    pub sums: &'static Summaries,
    pub sigs: BTreeMap<u32, Sig>,
    /// Use the names file's types and prototypes.
    pub typed: bool,
    /// The bits each function's result can have.
    pub bits: BTreeMap<u32, u32>,
}

/// A prototype's return type and parameters, each a name and a C type.
pub fn parse_proto(proto: &str) -> Option<(String, String, Vec<Par>)> {
    let open = proto.find('(')?;
    let head = proto[..open].trim();
    let cut = head.rfind(|c: char| !(c.is_alphanumeric() || c == '_'))?;
    let (ret, name) = (head[..=cut].trim(), &head[cut + 1..]);
    let (mut depth, mut close) = (0, None);
    for (i, c) in proto[open..].char_indices() {
        match c {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    close = Some(open + i);
                    break;
                }
            }
            _ => {}
        }
    }
    let inner = &proto[open + 1..close?];
    let mut parts = Vec::new();
    let (mut depth, mut start) = (0, 0);
    for (i, c) in inner.char_indices() {
        match c {
            '(' | '[' => depth += 1,
            ')' | ']' => depth -= 1,
            ',' if depth == 0 => {
                parts.push(&inner[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    parts.push(&inner[start..]);
    let mut out = Vec::new();
    for (i, p) in parts.iter().map(|p| p.trim()).enumerate() {
        if p.is_empty() || p == "void" {
            continue;
        }
        if p == "..." {
            out.push(Par {
                name: "...".into(),
                ty: "...".into(),
            });
            continue;
        }
        // `void (*func)(u8)`: the name is inside.
        if let Some(s) = p.find("(*") {
            let e = p[s + 2..].find(')')? + s + 2;
            let n = p[s + 2..e].trim();
            let n = if n.is_empty() {
                format!("arg{i}")
            } else {
                n.to_string()
            };
            out.push(Par {
                name: n,
                ty: format!("{}(*){}", &p[..s], &p[e + 1..]),
            });
            continue;
        }
        let arr = p.find('[').unwrap_or(p.len());
        let body = p[..arr].trim();
        let cut = body.rfind(|c: char| !(c.is_alphanumeric() || c == '_'));
        let (ty, n) = match cut {
            Some(c) if c + 1 < body.len() => (body[..=c].trim(), &body[c + 1..]),
            _ => (body, ""),
        };
        // `struct Foo` alone or a lone type name has no parameter name.
        let bare = ty.is_empty()
            || matches!(
                ty,
                "struct" | "union" | "enum" | "unsigned" | "signed" | "const"
            );
        let (ty, n) = if bare { (body, "") } else { (ty, n) };
        let ty = if arr < p.len() {
            format!("{ty} *")
        } else {
            ty.to_string()
        };
        out.push(Par {
            name: if n.is_empty() {
                format!("arg{i}")
            } else {
                n.to_string()
            },
            ty,
        });
    }
    Some((ret.to_string(), name.to_string(), out))
}

pub fn norm(t: &str) -> String {
    t.split_whitespace()
        .filter(|w| !matches!(*w, "const" | "volatile" | "static" | "extern" | "inline"))
        .collect::<Vec<_>>()
        .join(" ")
        .replace("*const", "*")
}

impl World {
    /// Words a C type takes: `None` if the map can't say.
    fn words(names: &SourceMap, t: &str) -> Option<u32> {
        let t = norm(t);
        if t.contains('*') || t.contains('(') {
            return Some(1);
        }
        match t.as_str() {
            "void" => return Some(0),
            "u64"
            | "s64"
            | "f64"
            | "double"
            | "long long"
            | "unsigned long long"
            | "long long int"
            | "long long unsigned int" => return Some(2),
            _ => {}
        }
        match names.types.get(&t) {
            Some(d) if d.kind != "enum" => Some(d.size.div_ceil(4)),
            None if t.starts_with("struct ") || t.starts_with("union ") => None,
            _ => Some(1),
        }
    }

    pub fn sig_of_proto(names: &SourceMap, proto: &str) -> Option<Sig> {
        let (ret, name, ps) = parse_proto(proto)?;
        let mut params = Vec::new();
        let rt = norm(&ret);
        let aggregate = !rt.contains('*') && names.types.get(&rt).is_some_and(|d| d.kind != "enum");
        let rw = Self::words(names, &ret)?;
        let mut r = rw as u8;
        if aggregate && rw > 1 || rw > 2 {
            params.push(Par {
                name: "result".into(),
                ty: format!("{rt} *"),
            });
            r = 0;
        }
        for p in ps {
            if p.ty == "..." {
                while params.len() < 4 {
                    params.push(Par {
                        name: format!("va{}", params.len()),
                        ty: "...".into(),
                    });
                }
                continue;
            }
            let n = Self::words(names, &p.ty)?;
            if n == 1 {
                params.push(Par {
                    name: p.name,
                    ty: norm(&p.ty),
                });
            } else {
                for i in 0..n {
                    params.push(Par {
                        name: format!("{}_{i}", p.name),
                        ty: String::new(),
                    });
                }
            }
        }
        Some(Sig {
            name,
            params,
            ret: r,
            ret_ty: rt,
            proto: true,
        })
    }

    /// `typed`: with the names file's types and prototypes; else only what
    /// a library's own code gives away (its division routines).
    pub fn load(rom_path: &str, names_path: &str, typed: bool) -> World {
        let rom: &'static [u8] =
            Box::leak(std::fs::read(rom_path).expect("rom").into_boxed_slice());
        let disc: &'static Discovery =
            Box::leak(Box::new(analysis::discovery::discover(rom.to_vec())));
        let ctx: &'static Ctx = Box::leak(Box::new(Ctx::new(rom, disc).with_library()));
        let sha = codegen::names::sha1_hex(rom);
        let alias: &'static SourceMap = Box::leak(Box::new(
            SourceMap::load(&sha, &[names_path]).expect("names"),
        ));
        let mut text = std::fs::read_to_string(names_path).unwrap();
        if !typed {
            text = format!("[map]\nrom_sha1 = \"{sha}\"\nformat = 1\n[functions]\n");
            for (k, i) in &alias.functions {
                if matches!(
                    i.name.as_str(),
                    "__divsi3" | "__udivsi3" | "__modsi3" | "__umodsi3"
                ) {
                    text.push_str(&format!("0x{k:08x} = {{ name = \"{}\" }}\n", i.name));
                }
            }
        }
        let fs: Vec<Func> = ctx
            .entries
            .par_iter()
            .map(|&e| build_func(ctx, e))
            .collect();
        let sums = summarize(ctx, &fs);
        let funcs: BTreeMap<u32, Func> = fs.into_iter().map(|f| (f.entry, f)).collect();
        let mut w = World {
            rom,
            ctx,
            names: alias,
            alias,
            base: Box::leak(vec![text].into_boxed_slice()),
            fn_names: BTreeMap::new(),
            funcs: Box::leak(Box::new(funcs)),
            sums: Box::leak(Box::new(sums)),
            sigs: BTreeMap::new(),
            typed: true,
            bits: BTreeMap::new(),
        };
        if !typed {
            w.names = w.map(None);
        }
        w.sign();
        w
    }

    fn map(&self, extra: Option<&str>) -> &'static SourceMap {
        let sha = codegen::names::sha1_hex(self.rom);
        let mut t: Vec<&str> = self.base.iter().map(String::as_str).collect();
        t.extend(extra);
        Box::leak(Box::new(
            SourceMap::from_texts(&sha, &t).unwrap_or_else(|e| panic!("facts: {e}")),
        ))
    }

    fn sign(&mut self) {
        for &k in self.funcs.keys() {
            self.sigs.insert(k, self.sig_for(k));
        }
        if self.sigs.values().any(|s| !s.proto) {
            self.stack_params();
        }
    }

    /// This world with someone's facts in it.
    pub fn with(&self, d: &crate::facts::Doc) -> World {
        let mut w = World {
            sigs: BTreeMap::new(),
            bits: self.bits.clone(),
            fn_names: d.funcs.clone(),
            ..*self
        };
        if !d.structs.is_empty() || !d.globals.is_empty() {
            w.names = w.map(Some(&d.toml(&codegen::names::sha1_hex(self.rom))));
        }
        w.sigs = self.sigs.clone();
        for (k, n) in &d.funcs {
            if let Some(s) = w.sigs.get_mut(k) {
                s.name = n.clone();
            }
        }
        for ((k, n), (name, t)) in &d.params {
            if let Some(p) = w.sigs.get_mut(k).and_then(|s| s.params.get_mut(*n)) {
                *p = Par {
                    name: name.clone(),
                    ty: t.clone(),
                };
            }
        }
        for (k, t) in &d.rets {
            if let Some(s) = w.sigs.get_mut(k) {
                s.ret_ty = t.clone();
                s.ret = if t == "void" { 0 } else { s.ret.max(1) };
            }
        }
        w
    }

    pub fn name(&self, k: u32) -> Option<String> {
        if let Some(n) = self.fn_names.get(&k) {
            return Some(n.clone());
        }
        self.names
            .functions
            .get(&k)
            .map(|i| i.name.clone())
            .or_else(|| self.names.data.get(&k).map(|i| i.name.clone()))
            .or_else(|| {
                let i = self.names.functions.get(&(k | 1))?;
                Some(i.name.clone())
            })
    }

    fn sig_for(&self, k: u32) -> Sig {
        if self.typed
            && let Some(p) = self
                .names
                .functions
                .get(&k)
                .and_then(|i| i.proto.as_deref())
            && let Some(s) = Self::sig_of_proto(self.names, p)
        {
            return s;
        }
        let name = self.name(k).unwrap_or(format!("f_{k:08x}"));
        let mut n = 0;
        let mut ret = 0;
        if let Some(s) = self.sums.get(k) {
            n = 8 - (s.params & 15).leading_zeros();
            let r = s.results as u8 | s.lr_left;
            ret = if r & 1 == 0 || s.lr_left & 1 != 0 {
                0
            } else if s.results & 2 != 0 && s.defines() & 2 != 0 {
                2
            } else {
                1
            };
        }
        let params = (0..n)
            .map(|i| Par {
                name: format!("a{i}"),
                ty: String::new(),
            })
            .collect();
        Sig {
            name,
            params,
            ret,
            ret_ty: if ret > 0 { "u32".into() } else { "void".into() },
            proto: false,
        }
    }

    /// Without prototypes, a function's stack parameters are the words it
    /// loads above its entry sp.
    fn stack_params(&mut self) {
        let found: Vec<(u32, usize)> = self
            .funcs
            .par_iter()
            .filter(|(k, _)| !self.sigs[k].proto)
            .filter_map(|(&k, _)| {
                let f = crate::build::build(self, k).ok()?;
                let n = crate::frame::incoming(&f);
                (n > 0).then_some((k, n))
            })
            .collect();
        for (k, n) in found {
            let s = self.sigs.get_mut(&k).unwrap();
            while s.params.len() < 4 + n {
                let i = s.params.len();
                s.params.push(Par {
                    name: format!("a{i}"),
                    ty: String::new(),
                });
            }
        }
    }

    pub fn find(&self, name: &str) -> Option<u32> {
        if let Some(h) = name.strip_prefix("0x").or_else(|| name.strip_prefix("f_")) {
            return u32::from_str_radix(h, 16).ok();
        }
        match self.alias.resolve(name) {
            Some((Kind::Func, k)) => Some(k),
            _ => self.fn_names.iter().find(|x| x.1 == name).map(|x| *x.0),
        }
    }

    pub fn rom_word(&self, a: u32) -> Option<u32> {
        let o = a.checked_sub(0x0800_0000)? as usize;
        Some(u32::from_le_bytes(self.rom.get(o..o + 4)?.try_into().ok()?))
    }
}

impl World {
    /// Whether a block's instructions name r13.
    pub fn touches_sp(&self, b: &codegen::func::GBlock) -> bool {
        b.insns.iter().any(|(_, i)| {
            let s = format!("{i:?}");
            s.contains("R13") || s.contains("Sp") || s.contains("SP")
        })
    }
}
