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
    pub funcs: BTreeMap<u32, Func>,
    pub sums: Summaries,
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
            out.push(Par { name: "...".into(), ty: "...".into() });
            continue;
        }
        // `void (*func)(u8)`: the name is inside.
        if let Some(s) = p.find("(*") {
            let e = p[s + 2..].find(')')? + s + 2;
            let n = p[s + 2..e].trim();
            let n = if n.is_empty() { format!("arg{i}") } else { n.to_string() };
            out.push(Par { name: n, ty: format!("{}(*){}", &p[..s], &p[e + 1..]) });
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
        let bare = ty.is_empty() || matches!(ty, "struct" | "union" | "enum" | "unsigned" | "signed" | "const");
        let (ty, n) = if bare { (body, "") } else { (ty, n) };
        let ty = if arr < p.len() { format!("{ty} *") } else { ty.to_string() };
        out.push(Par { name: if n.is_empty() { format!("arg{i}") } else { n.to_string() }, ty });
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
            "u64" | "s64" | "f64" | "double" | "long long" | "unsigned long long" | "long long int"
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
            params.push(Par { name: "result".into(), ty: format!("{rt} *") });
            r = 0;
        }
        for p in ps {
            if p.ty == "..." {
                while params.len() < 4 {
                    params.push(Par { name: format!("va{}", params.len()), ty: "...".into() });
                }
                continue;
            }
            let n = Self::words(names, &p.ty)?;
            if n == 1 {
                params.push(Par { name: p.name, ty: norm(&p.ty) });
            } else {
                for i in 0..n {
                    params.push(Par { name: format!("{}_{i}", p.name), ty: String::new() });
                }
            }
        }
        Some(Sig { name, params, ret: r, ret_ty: rt, proto: true })
    }

    pub fn load(rom_path: &str, names_path: Option<&str>, typed: bool) -> World {
        let rom: &'static [u8] = Box::leak(std::fs::read(rom_path).expect("rom").into_boxed_slice());
        let disc: &'static Discovery = Box::leak(Box::new(analysis::discovery::discover(rom.to_vec())));
        let ctx: &'static Ctx = Box::leak(Box::new(Ctx::new(rom, disc).with_library()));
        let paths: Vec<&str> = names_path.into_iter().collect();
        let names: &'static SourceMap =
            Box::leak(Box::new(SourceMap::load(&codegen::names::sha1_hex(rom), &paths).expect("names")));
        let fs: Vec<Func> = ctx.entries.par_iter().map(|&e| build_func(ctx, e)).collect();
        let sums = summarize(ctx, &fs);
        let funcs: BTreeMap<u32, Func> = fs.into_iter().map(|f| (f.entry, f)).collect();
        let mut w = World { rom, ctx, names, funcs, sums, sigs: BTreeMap::new(), typed, bits: BTreeMap::new() };
        for &k in w.funcs.keys() {
            w.sigs.insert(k, w.sig_for(k));
        }
        if !typed || w.sigs.values().any(|s| !s.proto) {
            w.stack_params();
        }
        w
    }

    pub fn name(&self, k: u32) -> Option<String> {
        if !self.typed {
            return None;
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
            && let Some(p) = self.names.functions.get(&k).and_then(|i| i.proto.as_deref())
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
            ret = if r & 1 == 0 || s.lr_left & 1 != 0 { 0 } else if s.results & 2 != 0 && s.defines() & 2 != 0 { 2 } else { 1 };
        }
        let params = (0..n).map(|i| Par { name: format!("a{i}"), ty: String::new() }).collect();
        Sig { name, params, ret, ret_ty: if ret > 0 { "u32".into() } else { "void".into() }, proto: false }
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
                s.params.push(Par { name: format!("a{i}"), ty: String::new() });
            }
        }
    }

    pub fn find(&self, name: &str) -> Option<u32> {
        if let Some(h) = name.strip_prefix("0x") {
            return u32::from_str_radix(h, 16).ok();
        }
        match self.names.resolve(name) {
            Some((Kind::Func, k)) => Some(k),
            _ => None,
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
